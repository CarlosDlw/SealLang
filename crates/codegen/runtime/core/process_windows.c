/*
 * Windows process backend for the Seal runtime, version 1.
 *
 * The backend converts canonical WTF-8 input to UTF-16 without replacing
 * unpaired surrogates, builds the inverse-CommandLineToArgvW command line and
 * environment block, creates the child suspended, assigns it to a private Job
 * Object with JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE through an explicit handle
 * list, and resumes it only after assignment succeeds.
 */

#if defined(_WIN32) && !defined(_WIN32_WINNT)
#define _WIN32_WINNT 0x0600
#endif

#include "seal_rt.h"
#include "process_internal.h"
#include "wtf8.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wchar.h>

#define SEAL_WIN_MAX_COMMAND_LINE 32767u
#define SEAL_WIN_DEFAULT_PATHEXT L".COM;.EXE;.BAT;.CMD"

typedef struct SealWinWide {
    wchar_t *text;
    size_t length;
} SealWinWide;

static void seal_win_note_error(int32_t *raw_error, int32_t value) {
    if (raw_error != NULL) {
        *raw_error = value;
    }
}

static int32_t seal_win_status(DWORD error, int32_t *raw_error) {
    seal_win_note_error(raw_error, (int32_t)error);
    switch (error) {
    case ERROR_FILE_NOT_FOUND:
    case ERROR_PATH_NOT_FOUND:
    case ERROR_INVALID_DRIVE:
    case ERROR_DIRECTORY:
        return SEAL_PROC_KIND_NOT_FOUND;
    case ERROR_ACCESS_DENIED:
    case ERROR_PRIVILEGE_NOT_HELD:
        return SEAL_PROC_KIND_PERMISSION_DENIED;
    case ERROR_ALREADY_EXISTS:
    case ERROR_FILE_EXISTS:
        return SEAL_PROC_KIND_ALREADY_EXISTS;
    case ERROR_INVALID_NAME:
    case ERROR_INVALID_PARAMETER:
    case ERROR_BAD_PATHNAME:
    case ERROR_FILENAME_EXCED_RANGE:
    case ERROR_INVALID_HANDLE:
        return SEAL_PROC_KIND_INVALID_INPUT;
    case ERROR_INVALID_DATA:
    case ERROR_BAD_EXE_FORMAT:
    case ERROR_EXE_MACHINE_TYPE_MISMATCH:
        return SEAL_PROC_KIND_INVALID_DATA;
    case ERROR_SHARING_VIOLATION:
    case ERROR_LOCK_VIOLATION:
        return SEAL_PROC_KIND_WOULD_BLOCK;
    case ERROR_DIR_NOT_EMPTY:
        return SEAL_PROC_KIND_DIRECTORY_NOT_EMPTY;
    case ERROR_WRITE_PROTECT:
        return SEAL_PROC_KIND_READ_ONLY;
    case ERROR_DISK_FULL:
    case ERROR_HANDLE_DISK_FULL:
        return SEAL_PROC_KIND_STORAGE_FULL;
    case ERROR_NOT_SAME_DEVICE:
        return SEAL_PROC_KIND_CROSSES_DEVICES;
    case ERROR_FILE_TOO_LARGE:
        return SEAL_PROC_KIND_FILE_TOO_LARGE;
    case ERROR_OPERATION_ABORTED:
        return SEAL_PROC_KIND_INTERRUPTED;
    case ERROR_BROKEN_PIPE:
    case ERROR_HANDLE_EOF:
    case ERROR_NO_DATA:
    case ERROR_PIPE_NOT_CONNECTED:
        return SEAL_PROC_KIND_UNEXPECTED_EOF;
    case ERROR_NOT_SUPPORTED:
    case ERROR_INVALID_FUNCTION:
    case ERROR_CALL_NOT_IMPLEMENTED:
        return SEAL_PROC_KIND_UNSUPPORTED;
    case ERROR_OUTOFMEMORY:
    case ERROR_NOT_ENOUGH_MEMORY:
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    default:
        return SEAL_PROC_KIND_OTHER;
    }
}

static void seal_win_wide_free(SealWinWide *wide) {
    free(wide->text);
    wide->text = NULL;
    wide->length = 0;
}

static int32_t seal_win_wide_copy(const wchar_t *source, size_t length,
                                  SealWinWide *out) {
    memset(out, 0, sizeof(*out));
    if (length > (size_t)INT_MAX || length > SIZE_MAX - 1 ||
        length > (SIZE_MAX / sizeof(wchar_t)) - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    wchar_t *copy = (wchar_t *)malloc((length + 1) * sizeof(wchar_t));
    if (copy == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    if (length != 0) {
        memcpy(copy, source, length * sizeof(wchar_t));
    }
    copy[length] = L'\0';
    out->text = copy;
    out->length = length;
    return 0;
}

static int32_t seal_win_wide_from_wtf8(const uint8_t *data, size_t length,
                                       SealWinWide *out, int32_t *raw_error) {
    memset(out, 0, sizeof(*out));
    if (data == NULL && length != 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    size_t count = 0;
    int32_t status = seal_wtf8_to_wide(data, length, NULL, 0, &count);
    if (status != 0) {
        return status;
    }
    if (count > (size_t)INT_MAX || count > SIZE_MAX - 1 ||
        count > (SIZE_MAX / sizeof(wchar_t)) - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    wchar_t *wide = (wchar_t *)malloc((count + 1) * sizeof(wchar_t));
    if (wide == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    if (count != 0) {
        status = seal_wtf8_to_wide(data, length, wide, count, &count);
        if (status != 0) {
            free(wide);
            return status;
        }
    }
    wide[count] = L'\0';
    out->text = wide;
    out->length = count;
    (void)raw_error;
    return 0;
}

static int seal_win_is_separator(wchar_t character) {
    return character == L'\\' || character == L'/';
}

static int seal_win_path_is_absolute(const wchar_t *path, size_t length) {
    if (length >= 2 && seal_win_is_separator(path[0]) &&
        seal_win_is_separator(path[1])) {
        return 1;
    }
    if (length >= 3 && path[1] == L':' &&
        seal_win_is_separator(path[2])) {
        return 1;
    }
    return 0;
}

static int32_t seal_win_append_path(const wchar_t *left, size_t left_length,
                                    const wchar_t *right, size_t right_length,
                                    SealWinWide *out, int32_t *raw_error) {
    memset(out, 0, sizeof(*out));
    int needs_separator = 0;
    if (left_length != 0 && right_length != 0 &&
        !seal_win_is_separator(left[left_length - 1]) &&
        !seal_win_is_separator(right[0])) {
        needs_separator = 1;
    }
    if (left_length > SIZE_MAX - right_length - 2) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    size_t total = left_length + (needs_separator ? 1 : 0) + right_length;
    if (total > (size_t)INT_MAX || total > (SIZE_MAX / sizeof(wchar_t)) - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    wchar_t *text = (wchar_t *)malloc((total + 1) * sizeof(wchar_t));
    if (text == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    size_t offset = 0;
    if (left_length != 0) {
        memcpy(text, left, left_length * sizeof(wchar_t));
        offset = left_length;
    }
    if (needs_separator) {
        text[offset++] = L'\\';
    }
    if (right_length != 0) {
        memcpy(text + offset, right, right_length * sizeof(wchar_t));
        offset += right_length;
    }
    text[offset] = L'\0';
    out->text = text;
    out->length = offset;
    (void)raw_error;
    return 0;
}

static int32_t seal_win_absolute_path(const wchar_t *path, size_t length,
                                      SealWinWide *out, int32_t *raw_error) {
    memset(out, 0, sizeof(*out));
    if (length > (size_t)INT_MAX || length > SIZE_MAX - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    wchar_t *terminated = (wchar_t *)malloc((length + 1) * sizeof(wchar_t));
    if (terminated == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    if (length != 0) {
        memcpy(terminated, path, length * sizeof(wchar_t));
    }
    terminated[length] = L'\0';
    DWORD needed = GetFullPathNameW(terminated, 0, NULL, NULL);
    if (needed == 0) {
        DWORD error = GetLastError();
        free(terminated);
        return seal_win_status(error, raw_error);
    }
    wchar_t *buffer = (wchar_t *)malloc((size_t)needed * sizeof(wchar_t));
    if (buffer == NULL) {
        free(terminated);
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    DWORD written = GetFullPathNameW(terminated, needed, buffer, NULL);
    free(terminated);
    if (written == 0 || written >= needed) {
        DWORD error = GetLastError();
        free(buffer);
        if (error == 0) {
            error = ERROR_INVALID_PARAMETER;
        }
        return seal_win_status(error, raw_error);
    }
    buffer[written] = L'\0';
    out->text = buffer;
    out->length = (size_t)written;
    return 0;
}

static int32_t seal_win_current_directory(SealWinWide *out,
                                          int32_t *raw_error) {
    memset(out, 0, sizeof(*out));
    DWORD needed = GetCurrentDirectoryW(0, NULL);
    if (needed == 0) {
        return seal_win_status(GetLastError(), raw_error);
    }
    wchar_t *buffer = (wchar_t *)malloc((size_t)needed * sizeof(wchar_t));
    if (buffer == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    DWORD written = GetCurrentDirectoryW(needed, buffer);
    if (written == 0 || written >= needed) {
        DWORD error = GetLastError();
        free(buffer);
        if (error == 0) {
            error = ERROR_INVALID_PARAMETER;
        }
        return seal_win_status(error, raw_error);
    }
    buffer[written] = L'\0';
    out->text = buffer;
    out->length = (size_t)written;
    return 0;
}

static int32_t seal_win_resolve_against_base(const SealWinWide *base,
                                             const wchar_t *path,
                                             size_t length, SealWinWide *out,
                                             int32_t *raw_error) {
    memset(out, 0, sizeof(*out));
    if (length == 0) {
        return seal_win_wide_copy(base->text, base->length, out);
    }
    if (seal_win_path_is_absolute(path, length)) {
        return seal_win_wide_copy(path, length, out);
    }
    if (seal_win_is_separator(path[0])) {
        if (base->length >= 2 && base->text[1] == L':') {
            if (length > SIZE_MAX - 2 - 1) {
                return SEAL_PROC_KIND_INVALID_INPUT;
            }
            wchar_t *buffer =
                (wchar_t *)malloc((length + 3) * sizeof(wchar_t));
            if (buffer == NULL) {
                return SEAL_PROC_KIND_OUT_OF_MEMORY;
            }
            buffer[0] = base->text[0];
            buffer[1] = L':';
            memcpy(buffer + 2, path, length * sizeof(wchar_t));
            buffer[length + 2] = L'\0';
            out->text = buffer;
            out->length = length + 2;
            return 0;
        }
        return seal_win_wide_copy(path, length, out);
    }
    if (length >= 2 && path[1] == L':') {
        wchar_t base_drive = base->text[0];
        wchar_t path_drive = path[0];
        if (base->length >= 2 && base->text[1] == L':' &&
            ((base_drive >= L'A' && base_drive <= L'Z'
                  ? base_drive + (L'a' - L'A')
                  : base_drive) ==
             (path_drive >= L'A' && path_drive <= L'Z'
                  ? path_drive + (L'a' - L'A')
                  : path_drive))) {
            return seal_win_append_path(base->text, base->length, path + 2,
                                        length - 2, out, raw_error);
        }
        return seal_win_absolute_path(path, length, out, raw_error);
    }
    return seal_win_append_path(base->text, base->length, path, length, out,
                                raw_error);
}

static int seal_win_needs_quotes(const wchar_t *text, size_t length) {
    if (length == 0) {
        return 1;
    }
    for (size_t index = 0; index < length; index++) {
        if (text[index] == L' ' || text[index] == L'\t' ||
            text[index] == L'"') {
            return 1;
        }
    }
    return 0;
}

static int seal_win_add_length(size_t *total, size_t amount) {
    if (*total > SIZE_MAX - amount) {
        return -1;
    }
    *total += amount;
    return 0;
}

static int seal_win_quoted_length(const SealWinWide *argument,
                                  size_t *out_length) {
    if (!seal_win_needs_quotes(argument->text, argument->length)) {
        *out_length = argument->length;
        return 0;
    }
    size_t needed = 2;
    size_t backslashes = 0;
    for (size_t index = 0; index < argument->length; index++) {
        wchar_t character = argument->text[index];
        if (character == L'\\') {
            backslashes++;
        } else if (character == L'"') {
            if (seal_win_add_length(&needed, 2 * backslashes + 1) != 0) {
                return -1;
            }
            backslashes = 0;
        } else {
            if (seal_win_add_length(&needed, backslashes + 1) != 0) {
                return -1;
            }
            backslashes = 0;
        }
    }
    if (seal_win_add_length(&needed, 2 * backslashes) != 0) {
        return -1;
    }
    *out_length = needed;
    return 0;
}

static void seal_win_emit_quoted(const SealWinWide *argument, wchar_t *out,
                                 size_t *position) {
    size_t pos = *position;
    if (!seal_win_needs_quotes(argument->text, argument->length)) {
        if (argument->length != 0) {
            memcpy(out + pos, argument->text,
                   argument->length * sizeof(wchar_t));
            pos += argument->length;
        }
        *position = pos;
        return;
    }
    out[pos++] = L'"';
    size_t backslashes = 0;
    for (size_t index = 0; index < argument->length; index++) {
        wchar_t character = argument->text[index];
        if (character == L'\\') {
            backslashes++;
        } else if (character == L'"') {
            for (size_t count = 0; count < 2 * backslashes + 1; count++) {
                out[pos++] = L'\\';
            }
            out[pos++] = L'"';
            backslashes = 0;
        } else {
            for (size_t count = 0; count < backslashes; count++) {
                out[pos++] = L'\\';
            }
            out[pos++] = character;
            backslashes = 0;
        }
    }
    for (size_t count = 0; count < 2 * backslashes; count++) {
        out[pos++] = L'\\';
    }
    out[pos++] = L'"';
    *position = pos;
}

static int32_t seal_win_build_command_line(const SealWinWide *tokens,
                                           size_t token_count,
                                           wchar_t **out_line,
                                           int32_t *raw_error) {
    size_t total = 0;
    for (size_t index = 0; index < token_count; index++) {
        size_t quoted = 0;
        if (seal_win_quoted_length(&tokens[index], &quoted) != 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (index != 0 && seal_win_add_length(&total, 1) != 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (seal_win_add_length(&total, quoted) != 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (total > SEAL_WIN_MAX_COMMAND_LINE) {
            if (raw_error != NULL) {
                *raw_error = (int32_t)ERROR_FILENAME_EXCED_RANGE;
            }
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
    }
    wchar_t *line = (wchar_t *)malloc((total + 1) * sizeof(wchar_t));
    if (line == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    size_t position = 0;
    for (size_t index = 0; index < token_count; index++) {
        if (index != 0) {
            line[position++] = L' ';
        }
        seal_win_emit_quoted(&tokens[index], line, &position);
    }
    line[position] = L'\0';
    *out_line = line;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    return 0;
}

typedef struct SealWinEnvList {
    SealWinWide *entries;
    size_t count;
    size_t capacity;
} SealWinEnvList;

static void seal_win_env_free(SealWinEnvList *list) {
    for (size_t index = 0; index < list->count; index++) {
        seal_win_wide_free(&list->entries[index]);
    }
    free(list->entries);
    list->entries = NULL;
    list->count = 0;
    list->capacity = 0;
}

static int seal_win_env_ensure(SealWinEnvList *list) {
    if (list->count > SIZE_MAX - 1) {
        return -1;
    }
    if (list->capacity >= list->count + 1) {
        return 0;
    }
    size_t needed = list->count + 1;
    size_t capacity = list->capacity == 0 ? 8 : list->capacity;
    while (capacity < needed) {
        if (capacity > SIZE_MAX / 2) {
            capacity = needed;
            break;
        }
        capacity *= 2;
    }
    if (capacity > SIZE_MAX / sizeof(SealWinWide)) {
        return -1;
    }
    SealWinWide *entries =
        (SealWinWide *)realloc(list->entries, capacity * sizeof(SealWinWide));
    if (entries == NULL) {
        return -1;
    }
    list->entries = entries;
    list->capacity = capacity;
    return 0;
}

static int seal_win_env_add(SealWinEnvList *list, SealWinWide entry) {
    if (seal_win_env_ensure(list) != 0) {
        return -1;
    }
    list->entries[list->count++] = entry;
    return 0;
}

static int seal_win_env_split(const SealWinWide *entry, size_t *name_length,
                              const wchar_t **value, size_t *value_length) {
    if (entry->length == 0) {
        return 0;
    }
    size_t start = entry->text[0] == L'=' ? 1 : 0;
    size_t index = start;
    while (index < entry->length && entry->text[index] != L'=') {
        index++;
    }
    if (index >= entry->length) {
        return 0;
    }
    *name_length = index;
    *value = entry->text + index + 1;
    *value_length = entry->length - index - 1;
    return 1;
}

static int seal_win_wide_equal_ci(const wchar_t *left, size_t left_length,
                                  const wchar_t *right, size_t right_length) {
    if (left_length != right_length) {
        return 0;
    }
    if (left_length == 0) {
        return 1;
    }
    return CompareStringOrdinal(left, (int)left_length, right,
                                (int)right_length, TRUE) == CSTR_EQUAL;
}

static void seal_win_env_remove(SealWinEnvList *list, const wchar_t *name,
                                size_t name_length) {
    size_t index = 0;
    while (index < list->count) {
        size_t entry_name_length = 0;
        const wchar_t *value = NULL;
        size_t value_length = 0;
        int is_entry = seal_win_env_split(&list->entries[index],
                                          &entry_name_length, &value,
                                          &value_length);
        if (is_entry && entry_name_length == name_length &&
            seal_win_wide_equal_ci(list->entries[index].text,
                                   entry_name_length, name, name_length)) {
            seal_win_wide_free(&list->entries[index]);
            if (index + 1 < list->count) {
                memmove(&list->entries[index], &list->entries[index + 1],
                        (list->count - index - 1) * sizeof(SealWinWide));
            }
            list->count--;
        } else {
            index++;
        }
    }
}

static int seal_win_env_lookup(const SealWinEnvList *list, const wchar_t *name,
                               size_t name_length, const wchar_t **value,
                               size_t *value_length) {
    for (size_t index = 0; index < list->count; index++) {
        size_t entry_name_length = 0;
        const wchar_t *entry_value = NULL;
        size_t entry_value_length = 0;
        if (!seal_win_env_split(&list->entries[index], &entry_name_length,
                                &entry_value, &entry_value_length)) {
            continue;
        }
        if (entry_name_length == name_length &&
            seal_win_wide_equal_ci(list->entries[index].text,
                                   entry_name_length, name, name_length)) {
            *value = entry_value;
            *value_length = entry_value_length;
            return 1;
        }
    }
    return 0;
}

static int seal_win_env_entry_valid(const wchar_t *text, size_t length) {
    if (length == 0) {
        return 0;
    }
    size_t start = text[0] == L'=' ? 1 : 0;
    for (size_t index = start; index < length; index++) {
        if (text[index] == L'=') {
            return 1;
        }
    }
    return 0;
}

static int32_t seal_win_build_environment(const SealProcRequest *request,
                                          SealWinEnvList *list,
                                          int32_t *raw_error) {
    memset(list, 0, sizeof(*list));
    if (request->env_inherit != 0) {
        wchar_t *block = GetEnvironmentStringsW();
        if (block == NULL) {
            return seal_win_status(GetLastError(), raw_error);
        }
        const wchar_t *entry = block;
        while (*entry != L'\0') {
            size_t length = wcslen(entry);
            if (seal_win_env_entry_valid(entry, length)) {
                SealWinWide copy;
                int32_t status = seal_win_wide_copy(entry, length, &copy);
                if (status != 0) {
                    FreeEnvironmentStringsW(block);
                    seal_win_env_free(list);
                    return status;
                }
                if (seal_win_env_add(list, copy) != 0) {
                    seal_win_wide_free(&copy);
                    FreeEnvironmentStringsW(block);
                    seal_win_env_free(list);
                    return SEAL_PROC_KIND_OUT_OF_MEMORY;
                }
            }
            entry += length + 1;
        }
        FreeEnvironmentStringsW(block);
    }

    for (size_t index = 0; index < request->environment_count; index++) {
        const SealProcEnvOp *operation = &request->environment[index];
        SealWinWide name;
        int32_t status = seal_win_wide_from_wtf8(operation->name.data,
                                                 operation->name.length, &name,
                                                 raw_error);
        if (status != 0) {
            seal_win_env_free(list);
            return status;
        }
        if (operation->op == SEAL_PROC_ENV_REMOVE) {
            seal_win_env_remove(list, name.text, name.length);
            seal_win_wide_free(&name);
            continue;
        }
        SealWinWide value;
        status = seal_win_wide_from_wtf8(operation->value.data,
                                         operation->value.length, &value,
                                         raw_error);
        if (status != 0) {
            seal_win_wide_free(&name);
            seal_win_env_free(list);
            return status;
        }
        seal_win_env_remove(list, name.text, name.length);
        if (name.length > SIZE_MAX - 1 - value.length ||
            name.length + 1 + value.length > (size_t)INT_MAX) {
            seal_win_wide_free(&name);
            seal_win_wide_free(&value);
            seal_win_env_free(list);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        size_t total = name.length + 1 + value.length;
        wchar_t *entry = (wchar_t *)malloc((total + 1) * sizeof(wchar_t));
        if (entry == NULL) {
            seal_win_wide_free(&name);
            seal_win_wide_free(&value);
            seal_win_env_free(list);
            return SEAL_PROC_KIND_OUT_OF_MEMORY;
        }
        memcpy(entry, name.text, name.length * sizeof(wchar_t));
        entry[name.length] = L'=';
        if (value.length != 0) {
            memcpy(entry + name.length + 1, value.text,
                   value.length * sizeof(wchar_t));
        }
        entry[total] = L'\0';
        SealWinWide combined;
        combined.text = entry;
        combined.length = total;
        seal_win_wide_free(&name);
        seal_win_wide_free(&value);
        if (seal_win_env_add(list, combined) != 0) {
            seal_win_wide_free(&combined);
            seal_win_env_free(list);
            return SEAL_PROC_KIND_OUT_OF_MEMORY;
        }
    }
    return 0;
}

static int seal_win_env_compare(const void *left, const void *right) {
    const SealWinWide *first = (const SealWinWide *)left;
    const SealWinWide *second = (const SealWinWide *)right;
    int result = CompareStringOrdinal(first->text, (int)first->length,
                                      second->text, (int)second->length,
                                      TRUE);
    if (result == CSTR_LESS_THAN) {
        return -1;
    }
    if (result == CSTR_GREATER_THAN) {
        return 1;
    }
    return 0;
}

static int32_t seal_win_build_environment_block(SealWinEnvList *list,
                                                wchar_t **out_block,
                                                int32_t *raw_error) {
    if (list->count > 1) {
        qsort(list->entries, list->count, sizeof(SealWinWide),
              seal_win_env_compare);
    }
    size_t total = 1;
    for (size_t index = 0; index < list->count; index++) {
        if (list->entries[index].length + 1 > SIZE_MAX - total) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        total += list->entries[index].length + 1;
    }
    if (total > (SIZE_MAX / sizeof(wchar_t))) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    wchar_t *block = (wchar_t *)malloc(total * sizeof(wchar_t));
    if (block == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    size_t position = 0;
    for (size_t index = 0; index < list->count; index++) {
        size_t length = list->entries[index].length;
        if (length != 0) {
            memcpy(block + position, list->entries[index].text,
                   length * sizeof(wchar_t));
            position += length;
        }
        block[position++] = L'\0';
    }
    block[position] = L'\0';
    *out_block = block;
    (void)raw_error;
    return 0;
}

static int32_t seal_win_try_candidate(const SealWinWide *base,
                                      const wchar_t *pathext,
                                      size_t pathext_length, SealWinWide *out,
                                      int *access_denied) {
    DWORD attributes = GetFileAttributesW(base->text);
    if (attributes != INVALID_FILE_ATTRIBUTES) {
        if ((attributes & FILE_ATTRIBUTE_DIRECTORY) == 0) {
            return seal_win_wide_copy(base->text, base->length, out);
        }
    } else {
        DWORD error = GetLastError();
        if (error == ERROR_ACCESS_DENIED) {
            *access_denied = 1;
        }
    }
    size_t start = 0;
    while (start <= pathext_length) {
        size_t end = start;
        while (end < pathext_length && pathext[end] != L';') {
            end++;
        }
        size_t extension_length = end - start;
        if (extension_length != 0) {
            if (base->length > SIZE_MAX - extension_length - 1 ||
                base->length + extension_length > (size_t)INT_MAX) {
                return SEAL_PROC_KIND_INVALID_INPUT;
            }
            size_t total = base->length + extension_length;
            wchar_t *candidate =
                (wchar_t *)malloc((total + 1) * sizeof(wchar_t));
            if (candidate == NULL) {
                return SEAL_PROC_KIND_OUT_OF_MEMORY;
            }
            memcpy(candidate, base->text, base->length * sizeof(wchar_t));
            memcpy(candidate + base->length, pathext + start,
                   extension_length * sizeof(wchar_t));
            candidate[total] = L'\0';
            DWORD candidate_attributes = GetFileAttributesW(candidate);
            if (candidate_attributes != INVALID_FILE_ATTRIBUTES) {
                if ((candidate_attributes & FILE_ATTRIBUTE_DIRECTORY) == 0) {
                    out->text = candidate;
                    out->length = total;
                    return 0;
                }
            } else {
                DWORD error = GetLastError();
                if (error == ERROR_ACCESS_DENIED) {
                    *access_denied = 1;
                }
            }
            free(candidate);
        }
        if (end == pathext_length) {
            break;
        }
        start = end + 1;
    }
    return 1;
}

static int32_t seal_win_find_program(const SealWinWide *program,
                                     const SealWinWide *base,
                                     const SealWinEnvList *env,
                                     SealWinWide *resolved,
                                     int32_t *raw_error) {
    int path_like = 0;
    for (size_t index = 0; index < program->length; index++) {
        wchar_t character = program->text[index];
        if (seal_win_is_separator(character) || character == L':') {
            path_like = 1;
            break;
        }
    }
    if (path_like) {
        return seal_win_resolve_against_base(base, program->text,
                                             program->length, resolved,
                                             raw_error);
    }
    const wchar_t *path = NULL;
    size_t path_length = 0;
    if (!seal_win_env_lookup(env, L"PATH", 4, &path, &path_length)) {
        seal_win_note_error(raw_error, ERROR_FILE_NOT_FOUND);
        return SEAL_PROC_KIND_NOT_FOUND;
    }
    const wchar_t *pathext = SEAL_WIN_DEFAULT_PATHEXT;
    size_t pathext_length = wcslen(SEAL_WIN_DEFAULT_PATHEXT);
    const wchar_t *configured = NULL;
    size_t configured_length = 0;
    if (seal_win_env_lookup(env, L"PATHEXT", 7, &configured,
                            &configured_length)) {
        pathext = configured;
        pathext_length = configured_length;
    }
    int access_denied = 0;
    size_t start = 0;
    for (;;) {
        size_t end = start;
        while (end < path_length && path[end] != L';') {
            end++;
        }
        SealWinWide directory;
        int32_t status = seal_win_resolve_against_base(
            base, path + start, end - start, &directory, raw_error);
        if (status != 0) {
            return status;
        }
        SealWinWide candidate_base;
        status = seal_win_append_path(directory.text, directory.length,
                                      program->text, program->length,
                                      &candidate_base, raw_error);
        seal_win_wide_free(&directory);
        if (status != 0) {
            return status;
        }
        status = seal_win_try_candidate(&candidate_base, pathext,
                                        pathext_length, resolved,
                                        &access_denied);
        seal_win_wide_free(&candidate_base);
        if (status == 0) {
            return 0;
        }
        if (status != 1) {
            return status;
        }
        if (end == path_length) {
            break;
        }
        start = end + 1;
    }
    if (access_denied) {
        seal_win_note_error(raw_error, ERROR_ACCESS_DENIED);
        return SEAL_PROC_KIND_PERMISSION_DENIED;
    }
    seal_win_note_error(raw_error, ERROR_FILE_NOT_FOUND);
    return SEAL_PROC_KIND_NOT_FOUND;
}

static void seal_win_close_handle(HANDLE *handle) {
    if (*handle != NULL && *handle != INVALID_HANDLE_VALUE) {
        CloseHandle(*handle);
    }
    *handle = NULL;
}

static int seal_win_make_inheritable_duplicate(HANDLE source, HANDLE *out,
                                               int32_t *raw_error) {
    HANDLE duplicate = NULL;
    if (!DuplicateHandle(GetCurrentProcess(), source, GetCurrentProcess(),
                         &duplicate, 0, TRUE, DUPLICATE_SAME_ACCESS)) {
        return seal_win_status(GetLastError(), raw_error);
    }
    *out = duplicate;
    return 0;
}

static int32_t seal_win_prepare_stdio(const SealProcRequest *request,
                                      HANDLE child_handles[3],
                                      HANDLE parent_pipes[3], DWORD *out_count,
                                      HANDLE inherit_list[3],
                                      int32_t *raw_error) {
    DWORD std_handles[3] = {STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
                            STD_ERROR_HANDLE};
    SECURITY_ATTRIBUTES attributes;
    memset(&attributes, 0, sizeof(attributes));
    attributes.nLength = sizeof(attributes);
    attributes.bInheritHandle = TRUE;
    *out_count = 0;
    for (size_t index = 0; index < 3; index++) {
        uint32_t mode = request->stdio_modes[index];
        if (mode == SEAL_PROC_STDIO_INHERIT) {
            HANDLE parent_handle = GetStdHandle(std_handles[index]);
            if (parent_handle == NULL ||
                parent_handle == INVALID_HANDLE_VALUE) {
                child_handles[index] = NULL;
            } else {
                HANDLE duplicate = NULL;
                if (!DuplicateHandle(GetCurrentProcess(), parent_handle,
                                     GetCurrentProcess(), &duplicate, 0, TRUE,
                                     DUPLICATE_SAME_ACCESS)) {
                    return seal_win_status(GetLastError(), raw_error);
                }
                child_handles[index] = duplicate;
            }
        } else if (mode == SEAL_PROC_STDIO_NULL) {
            HANDLE handle = CreateFileW(
                L"NUL", GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE, &attributes, OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL, NULL);
            if (handle == INVALID_HANDLE_VALUE) {
                return seal_win_status(GetLastError(), raw_error);
            }
            child_handles[index] = handle;
        } else if (mode == SEAL_PROC_STDIO_FILE) {
            uint64_t raw = request->stdio_files[index];
            if (raw == 0 || raw == SEAL_PROC_NO_HANDLE) {
                return SEAL_PROC_KIND_INVALID_INPUT;
            }
            HANDLE duplicate = NULL;
            int32_t status = seal_win_make_inheritable_duplicate(
                (HANDLE)(uintptr_t)raw, &duplicate, raw_error);
            if (status != 0) {
                return status;
            }
            child_handles[index] = duplicate;
        } else {
            HANDLE read_end = NULL;
            HANDLE write_end = NULL;
            if (!CreatePipe(&read_end, &write_end, &attributes, 0)) {
                return seal_win_status(GetLastError(), raw_error);
            }
            if (!SetHandleInformation(index == 0 ? write_end : read_end,
                                      HANDLE_FLAG_INHERIT, 0)) {
                DWORD error = GetLastError();
                CloseHandle(read_end);
                CloseHandle(write_end);
                return seal_win_status(error, raw_error);
            }
            if (index == 0) {
                child_handles[0] = read_end;
                parent_pipes[0] = write_end;
            } else {
                child_handles[index] = write_end;
                parent_pipes[index] = read_end;
            }
        }
        if (child_handles[index] != NULL) {
            inherit_list[(*out_count)++] = child_handles[index];
        }
    }
    return 0;
}

static void seal_win_terminate_for_cleanup(HANDLE process, HANDLE job) {
    if (job != NULL && job != INVALID_HANDLE_VALUE) {
        TerminateJobObject(job, 1);
    }
    if (process != NULL && process != INVALID_HANDLE_VALUE) {
        TerminateProcess(process, 1);
        WaitForSingleObject(process, INFINITE);
    }
}

int32_t seal_proc_platform_spawn(const SealProcRequest *request,
                                 SealProcSpawned *out, int32_t *raw_error) {
    if (request->argument_count > SIZE_MAX - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    size_t token_count = request->argument_count + 1;
    SealWinWide *tokens =
        (SealWinWide *)calloc(token_count, sizeof(SealWinWide));
    if (tokens == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    SealWinEnvList env;
    memset(&env, 0, sizeof(env));
    SealWinWide cwd;
    memset(&cwd, 0, sizeof(cwd));
    SealWinWide base;
    memset(&base, 0, sizeof(base));
    SealWinWide resolved;
    memset(&resolved, 0, sizeof(resolved));
    wchar_t *command_line = NULL;
    wchar_t *environment_block = NULL;
    HANDLE child_handles[3] = {NULL, NULL, NULL};
    HANDLE parent_pipes[3] = {NULL, NULL, NULL};
    HANDLE inherit_list[3] = {NULL, NULL, NULL};
    DWORD inherit_count = 0;
    HANDLE job = NULL;
    HANDLE process = NULL;
    HANDLE thread = NULL;
    LPPROC_THREAD_ATTRIBUTE_LIST attributes = NULL;
    int attributes_initialized = 0;
    int32_t status = 0;

    status = seal_win_wide_from_wtf8(request->program, request->program_length,
                                     &tokens[0], raw_error);
    if (status != 0) {
        goto done;
    }
    for (size_t index = 0; index < request->argument_count; index++) {
        status = seal_win_wide_from_wtf8(
            request->arguments[index].data, request->arguments[index].length,
            &tokens[index + 1], raw_error);
        if (status != 0) {
            goto done;
        }
    }
    status = seal_win_build_command_line(tokens, token_count, &command_line,
                                         raw_error);
    if (status != 0) {
        goto done;
    }

    status = seal_win_build_environment(request, &env, raw_error);
    if (status != 0) {
        goto done;
    }
    if (request->has_cwd) {
        status = seal_win_wide_from_wtf8(request->cwd, request->cwd_length,
                                         &cwd, raw_error);
        if (status != 0) {
            goto done;
        }
        if (cwd.length == 0) {
            status = seal_win_current_directory(&base, raw_error);
        } else {
            status = seal_win_absolute_path(cwd.text, cwd.length, &base,
                                            raw_error);
        }
        if (status != 0) {
            goto done;
        }
    } else {
        status = seal_win_current_directory(&base, raw_error);
        if (status != 0) {
            goto done;
        }
    }
    status = seal_win_find_program(&tokens[0], &base, &env, &resolved,
                                   raw_error);
    if (status != 0) {
        goto done;
    }
    status = seal_win_build_environment_block(&env, &environment_block,
                                              raw_error);
    if (status != 0) {
        goto done;
    }
    status = seal_win_prepare_stdio(request, child_handles, parent_pipes,
                                    &inherit_count, inherit_list, raw_error);
    if (status != 0) {
        goto done;
    }

    job = CreateJobObjectW(NULL, NULL);
    if (job == NULL) {
        status = seal_win_status(GetLastError(), raw_error);
        goto done;
    }
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION job_info;
    memset(&job_info, 0, sizeof(job_info));
    job_info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!SetInformationJobObject(job, JobObjectExtendedLimitInformation,
                                 &job_info, sizeof(job_info))) {
        status = seal_win_status(GetLastError(), raw_error);
        goto done;
    }

    STARTUPINFOEXW startup;
    memset(&startup, 0, sizeof(startup));
    startup.StartupInfo.cb = sizeof(STARTUPINFOW);
    startup.StartupInfo.dwFlags =
        inherit_count != 0 ? STARTF_USESTDHANDLES : 0;
    startup.StartupInfo.hStdInput = child_handles[0];
    startup.StartupInfo.hStdOutput = child_handles[1];
    startup.StartupInfo.hStdError = child_handles[2];
    DWORD creation_flags = CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;
    BOOL inherit_handles = FALSE;
    if (inherit_count != 0) {
        startup.StartupInfo.cb = sizeof(STARTUPINFOEXW);
        SIZE_T attribute_size = 0;
        (void)InitializeProcThreadAttributeList(NULL, 1, 0, &attribute_size);
        if (attribute_size == 0) {
            DWORD error = GetLastError();
            if (error == 0) {
                error = ERROR_INVALID_PARAMETER;
            }
            status = seal_win_status(error, raw_error);
            goto done;
        }
        attributes = (LPPROC_THREAD_ATTRIBUTE_LIST)malloc(attribute_size);
        if (attributes == NULL) {
            status = SEAL_PROC_KIND_OUT_OF_MEMORY;
            goto done;
        }
        if (!InitializeProcThreadAttributeList(attributes, 1, 0,
                                               &attribute_size)) {
            status = seal_win_status(GetLastError(), raw_error);
            goto done;
        }
        attributes_initialized = 1;
        if (!UpdateProcThreadAttribute(
                attributes, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                inherit_list, (SIZE_T)inherit_count * sizeof(HANDLE), NULL,
                NULL)) {
            status = seal_win_status(GetLastError(), raw_error);
            goto done;
        }
        startup.lpAttributeList = attributes;
        creation_flags |= EXTENDED_STARTUPINFO_PRESENT;
        inherit_handles = TRUE;
    }

    PROCESS_INFORMATION process_info;
    memset(&process_info, 0, sizeof(process_info));
    if (!CreateProcessW(resolved.text, command_line, NULL, NULL,
                        inherit_handles, creation_flags, environment_block,
                        request->has_cwd ? cwd.text : NULL,
                        (LPSTARTUPINFOW)&startup, &process_info)) {
        status = seal_win_status(GetLastError(), raw_error);
        goto done;
    }
    process = process_info.hProcess;
    thread = process_info.hThread;
    if (!AssignProcessToJobObject(job, process)) {
        status = seal_win_status(GetLastError(), raw_error);
        goto done;
    }
    if (ResumeThread(thread) == (DWORD)-1) {
        status = seal_win_status(GetLastError(), raw_error);
        goto done;
    }

    out->process = (uint64_t)(uintptr_t)process;
    out->control = (uint64_t)(uintptr_t)job;
    out->pid = (uint32_t)process_info.dwProcessId;
    out->stdin_handle = parent_pipes[0] != NULL
                            ? (uint64_t)(uintptr_t)parent_pipes[0]
                            : SEAL_PROC_NO_HANDLE;
    out->stdout_handle = parent_pipes[1] != NULL
                             ? (uint64_t)(uintptr_t)parent_pipes[1]
                             : SEAL_PROC_NO_HANDLE;
    out->stderr_handle = parent_pipes[2] != NULL
                             ? (uint64_t)(uintptr_t)parent_pipes[2]
                             : SEAL_PROC_NO_HANDLE;
    process = NULL;
    job = NULL;
    for (size_t index = 0; index < 3; index++) {
        parent_pipes[index] = NULL;
    }
    status = 0;

done:
    if (status != 0) {
        seal_win_terminate_for_cleanup(process, job);
    }
    seal_win_close_handle(&thread);
    seal_win_close_handle(&process);
    seal_win_close_handle(&job);
    for (size_t index = 0; index < 3; index++) {
        seal_win_close_handle(&parent_pipes[index]);
        seal_win_close_handle(&child_handles[index]);
    }
    if (attributes_initialized) {
        DeleteProcThreadAttributeList(attributes);
    }
    free(attributes);
    for (size_t index = 0; index < token_count; index++) {
        seal_win_wide_free(&tokens[index]);
    }
    free(tokens);
    seal_win_env_free(&env);
    seal_win_wide_free(&cwd);
    seal_win_wide_free(&base);
    seal_win_wide_free(&resolved);
    free(command_line);
    free(environment_block);
    return status;
}

static int seal_win_deadline_ms(int64_t timeout_seconds, int32_t timeout_nanos,
                                int *infinite, uint64_t *deadline_ms) {
    if (timeout_seconds < 0) {
        *infinite = 1;
        return 0;
    }
    *infinite = 0;
    uint64_t milliseconds = 0;
    if ((uint64_t)timeout_seconds > (UINT64_MAX - 1000) / 1000) {
        milliseconds = UINT64_MAX;
    } else {
        milliseconds = (uint64_t)timeout_seconds * 1000;
        uint64_t extra =
            ((uint64_t)timeout_nanos + 999999) / 1000000;
        if (milliseconds > UINT64_MAX - extra) {
            milliseconds = UINT64_MAX;
        } else {
            milliseconds += extra;
        }
    }
    uint64_t now = GetTickCount64();
    if (milliseconds > UINT64_MAX - now) {
        *deadline_ms = UINT64_MAX;
    } else {
        *deadline_ms = now + milliseconds;
    }
    return 0;
}

static int32_t seal_win_fill_wait(HANDLE process, SealProcWait *out_wait,
                                  int32_t *raw_error) {
    DWORD code = 0;
    if (!GetExitCodeProcess(process, &code)) {
        return seal_win_status(GetLastError(), raw_error);
    }
    memset(out_wait, 0, sizeof(*out_wait));
    out_wait->state = SEAL_PROC_WAIT_STATE_EXITED;
    out_wait->has_exit_code = 1;
    out_wait->exit_code = (uint32_t)code;
    return 0;
}

int32_t seal_proc_platform_wait(uint64_t process, int64_t timeout_seconds,
                                int32_t timeout_nanos, SealProcWait *out_wait,
                                int32_t *raw_error) {
    if (process == 0 || process == SEAL_PROC_NO_HANDLE) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    HANDLE handle = (HANDLE)(uintptr_t)process;
    memset(out_wait, 0, sizeof(*out_wait));
    int infinite = 0;
    uint64_t deadline = 0;
    seal_win_deadline_ms(timeout_seconds, timeout_nanos, &infinite, &deadline);
    for (;;) {
        DWORD wait_ms;
        if (infinite) {
            wait_ms = INFINITE;
        } else {
            uint64_t now = GetTickCount64();
            if (now >= deadline) {
                wait_ms = 0;
            } else {
                uint64_t remaining = deadline - now;
                wait_ms = remaining > (uint64_t)INFINITE - 1
                              ? INFINITE - 1
                              : (DWORD)remaining;
            }
        }
        DWORD result = WaitForSingleObject(handle, wait_ms);
        if (result == WAIT_OBJECT_0) {
            return seal_win_fill_wait(handle, out_wait, raw_error);
        }
        if (result == WAIT_TIMEOUT) {
            if (!infinite && GetTickCount64() >= deadline) {
                memset(out_wait, 0, sizeof(*out_wait));
                return 1;
            }
            continue;
        }
        if (result == WAIT_FAILED) {
            return seal_win_status(GetLastError(), raw_error);
        }
        seal_win_note_error(raw_error, 0);
        return SEAL_PROC_KIND_OTHER;
    }
}

static int32_t seal_win_probe_pipes(uint64_t stdout_handle,
                                    uint64_t stderr_handle,
                                    uint32_t *out_events,
                                    int32_t *raw_error) {
    const uint64_t handles[2] = {stdout_handle, stderr_handle};
    const uint32_t bits[2] = {SEAL_PROC_EVENT_STDOUT_READABLE,
                              SEAL_PROC_EVENT_STDERR_READABLE};
    for (size_t index = 0; index < 2; index++) {
        if (handles[index] == SEAL_PROC_NO_HANDLE) {
            continue;
        }
        if (handles[index] == 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        HANDLE handle = (HANDLE)(uintptr_t)handles[index];
        DWORD available = 0;
        if (PeekNamedPipe(handle, NULL, 0, NULL, &available, NULL)) {
            if (available > 0) {
                *out_events |= bits[index];
            }
            continue;
        }
        DWORD error = GetLastError();
        if (error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF ||
            error == ERROR_NO_DATA || error == ERROR_PIPE_NOT_CONNECTED) {
            *out_events |= bits[index];
            continue;
        }
        return seal_win_status(error, raw_error);
    }
    return 0;
}

int32_t seal_proc_platform_ready(uint64_t process, uint64_t stdin_handle,
                                 uint64_t stdout_handle,
                                 uint64_t stderr_handle, uint32_t want_write,
                                 int64_t timeout_seconds,
                                 int32_t timeout_nanos, uint32_t *out_events,
                                 int32_t *raw_error) {
    (void)stdin_handle;
    (void)want_write;
    if (process == SEAL_PROC_NO_HANDLE) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (stdout_handle == 0 && stdout_handle != SEAL_PROC_NO_HANDLE) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (stderr_handle == 0 && stderr_handle != SEAL_PROC_NO_HANDLE) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    HANDLE handle = (HANDLE)(uintptr_t)process;
    *out_events = 0;
    int infinite = 0;
    uint64_t deadline = 0;
    seal_win_deadline_ms(timeout_seconds, timeout_nanos, &infinite, &deadline);
    for (;;) {
        uint32_t events = 0;
        if (process != 0) {
            DWORD waited = WaitForSingleObject(handle, 0);
            if (waited == WAIT_OBJECT_0) {
                events |= SEAL_PROC_EVENT_EXITED;
            } else if (waited == WAIT_FAILED) {
                return seal_win_status(GetLastError(), raw_error);
            } else if (waited != WAIT_TIMEOUT) {
                seal_win_note_error(raw_error, 0);
                return SEAL_PROC_KIND_OTHER;
            }
        }
        int32_t status = seal_win_probe_pipes(stdout_handle, stderr_handle,
                                              &events, raw_error);
        if (status != 0) {
            *out_events = 0;
            return status;
        }
        if (events != 0) {
            *out_events = events;
            return 0;
        }
        uint64_t now = GetTickCount64();
        uint64_t slice_ms = 0;
        if (!infinite) {
            if (now >= deadline) {
                *out_events = 0;
                return 1;
            }
            uint64_t remaining = deadline - now;
            slice_ms = remaining > 5 ? 5 : remaining;
        } else {
            slice_ms = 5;
        }
        DWORD slice = slice_ms == 0 ? 1 : (DWORD)slice_ms;
        if (process != 0) {
            DWORD result = WaitForSingleObject(handle, slice);
            if (result == WAIT_FAILED) {
                return seal_win_status(GetLastError(), raw_error);
            }
            if (result == WAIT_ABANDONED) {
                seal_win_note_error(raw_error, 0);
                return SEAL_PROC_KIND_OTHER;
            }
        } else {
            Sleep(slice);
        }
    }
}

static int32_t seal_win_terminate_impl(uint64_t process, uint64_t group,
                                       int32_t target_tree,
                                       int32_t *raw_error) {
    if (target_tree) {
        if (group == 0 || group == SEAL_PROC_NO_HANDLE) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (!TerminateJobObject((HANDLE)(uintptr_t)group, 1)) {
            return seal_win_status(GetLastError(), raw_error);
        }
        return 0;
    }
    if (process == 0 || process == SEAL_PROC_NO_HANDLE) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (!TerminateProcess((HANDLE)(uintptr_t)process, 1)) {
        return seal_win_status(GetLastError(), raw_error);
    }
    return 0;
}

int32_t seal_proc_platform_terminate(uint64_t process, uint64_t group,
                                     int32_t target_tree,
                                     int32_t *raw_error) {
    return seal_win_terminate_impl(process, group, target_tree, raw_error);
}

int32_t seal_proc_platform_kill(uint64_t process, uint64_t group,
                                int32_t target_tree, int32_t *raw_error) {
    return seal_win_terminate_impl(process, group, target_tree, raw_error);
}

int32_t seal_proc_platform_send_signal(uint64_t process, int32_t signal,
                                       int32_t *raw_error) {
    (void)process;
    (void)signal;
    seal_win_note_error(raw_error, (int32_t)ERROR_CALL_NOT_IMPLEMENTED);
    return SEAL_PROC_KIND_UNSUPPORTED;
}

static int seal_win_close_reported(HANDLE *handle, DWORD *first_error) {
    if (*handle == NULL || *handle == INVALID_HANDLE_VALUE) {
        *handle = NULL;
        return 0;
    }
    if (!CloseHandle(*handle) && *first_error == 0) {
        *first_error = GetLastError();
    }
    *handle = NULL;
    return *first_error == 0;
}

int32_t seal_proc_platform_detach(uint64_t process, uint64_t group,
                                  int32_t *raw_error) {
    (void)process;
    HANDLE job_handle = (HANDLE)(uintptr_t)group;
    if (group == 0 || group == SEAL_PROC_NO_HANDLE) {
        return 0;
    }
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION job_info;
    memset(&job_info, 0, sizeof(job_info));
    if (!SetInformationJobObject(job_handle,
                                 JobObjectExtendedLimitInformation,
                                 &job_info, sizeof(job_info))) {
        return seal_win_status(GetLastError(), raw_error);
    }
    return 0;
}

int32_t seal_proc_platform_release(uint64_t process, uint64_t group,
                                   int32_t detach, int32_t *raw_error) {
    HANDLE process_handle = (HANDLE)(uintptr_t)process;
    HANDLE job_handle = (HANDLE)(uintptr_t)group;
    if (process == 0 || process == SEAL_PROC_NO_HANDLE) {
        process_handle = NULL;
    }
    if (group == 0 || group == SEAL_PROC_NO_HANDLE) {
        job_handle = NULL;
    }
    if (detach) {
        if (job_handle != NULL) {
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION job_info;
            memset(&job_info, 0, sizeof(job_info));
            if (!SetInformationJobObject(job_handle,
                                         JobObjectExtendedLimitInformation,
                                         &job_info, sizeof(job_info))) {
                return seal_win_status(GetLastError(), raw_error);
            }
        }
    }
    DWORD first_error = 0;
    (void)seal_win_close_reported(&process_handle, &first_error);
    (void)seal_win_close_reported(&job_handle, &first_error);
    if (first_error != 0) {
        return seal_win_status(first_error, raw_error);
    }
    return 0;
}

#define SEAL_WIN_INPUT_CHUNK 4096u

typedef struct SealWinInputPump {
    HANDLE pipe;
    const uint8_t *data;
    size_t length;
    volatile LONG64 written;
    volatile LONG cancel;
    volatile LONG state;
    DWORD write_error;
    HANDLE thread;
} SealWinInputPump;

static DWORD WINAPI seal_win_input_thread(LPVOID parameter) {
    SealWinInputPump *pump = (SealWinInputPump *)parameter;
    size_t offset = 0;
    while (offset < pump->length) {
        if (InterlockedCompareExchange(&pump->cancel, 0, 0) != 0) {
            InterlockedExchange(&pump->state,
                                SEAL_PROC_INPUT_STATE_CANCELLED);
            return 0;
        }
        size_t remaining = pump->length - offset;
        DWORD chunk = remaining > SEAL_WIN_INPUT_CHUNK
                          ? SEAL_WIN_INPUT_CHUNK
                          : (DWORD)remaining;
        DWORD count = 0;
        if (!WriteFile(pump->pipe, pump->data + offset, chunk, &count, NULL)) {
            DWORD error = GetLastError();
            if (InterlockedCompareExchange(&pump->cancel, 0, 0) != 0) {
                InterlockedExchange(&pump->state,
                                    SEAL_PROC_INPUT_STATE_CANCELLED);
                return 0;
            }
            if (error == ERROR_BROKEN_PIPE || error == ERROR_NO_DATA ||
                error == ERROR_PIPE_NOT_CONNECTED ||
                error == ERROR_HANDLE_EOF) {
                InterlockedExchange(&pump->state,
                                    SEAL_PROC_INPUT_STATE_BROKEN_PIPE);
                return 0;
            }
            pump->write_error = error;
            InterlockedExchange(&pump->state, SEAL_PROC_INPUT_STATE_ERROR);
            return 0;
        }
        if (count == 0) {
            InterlockedExchange(&pump->state,
                                SEAL_PROC_INPUT_STATE_BROKEN_PIPE);
            return 0;
        }
        offset += (size_t)count;
        InterlockedExchange64(&pump->written, (LONG64)offset);
    }
    InterlockedExchange(&pump->state, SEAL_PROC_INPUT_STATE_DONE);
    return 0;
}

int32_t seal_proc_platform_input_start(uint64_t pipe, const uint8_t *data,
                                       size_t length, uint64_t *out_pump,
                                       int32_t *raw_error) {
    *out_pump = 0;
    if (pipe == 0 || pipe == SEAL_PROC_NO_HANDLE || data == NULL ||
        length == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealWinInputPump *pump = (SealWinInputPump *)calloc(1, sizeof(*pump));
    if (pump == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    pump->pipe = (HANDLE)(uintptr_t)pipe;
    pump->data = data;
    pump->length = length;
    InterlockedExchange(&pump->cancel, 0);
    InterlockedExchange64(&pump->written, 0);
    InterlockedExchange(&pump->state, SEAL_PROC_INPUT_STATE_RUNNING);
    pump->thread = CreateThread(NULL, 0, seal_win_input_thread, pump, 0,
                                NULL);
    if (pump->thread == NULL) {
        DWORD error = GetLastError();
        free(pump);
        return seal_win_status(error, raw_error);
    }
    *out_pump = (uint64_t)(uintptr_t)pump;
    return 0;
}

int32_t seal_proc_platform_input_poll(uint64_t id, int32_t *out_state,
                                      size_t *out_written,
                                      int32_t *raw_error) {
    (void)raw_error;
    if (id == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealWinInputPump *pump = (SealWinInputPump *)(uintptr_t)id;
    *out_state = (int32_t)InterlockedCompareExchange(&pump->state, 0, 0);
    LONG64 written = InterlockedCompareExchange64(&pump->written, 0, 0);
    *out_written = written < 0 ? 0 : (size_t)written;
    return 0;
}

int32_t seal_proc_platform_input_finish(uint64_t id, int32_t cancel,
                                        int32_t *out_state,
                                        size_t *out_written,
                                        int32_t *raw_error) {
    if (id == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealWinInputPump *pump = (SealWinInputPump *)(uintptr_t)id;
    if (cancel != 0) {
        InterlockedExchange(&pump->cancel, 1);
        for (int attempt = 0;; attempt++) {
            DWORD waited = WaitForSingleObject(pump->thread, 0);
            if (waited == WAIT_OBJECT_0) {
                break;
            }
            if (waited == WAIT_FAILED) {
                DWORD error = GetLastError();
                (void)CloseHandle(pump->thread);
                free(pump);
                return seal_win_status(error, raw_error);
            }
            if (attempt >= 400) {
                (void)TerminateThread(pump->thread, 0);
                (void)WaitForSingleObject(pump->thread, INFINITE);
                break;
            }
            (void)CancelSynchronousIo(pump->thread);
            waited = WaitForSingleObject(pump->thread, 25);
            if (waited == WAIT_OBJECT_0) {
                break;
            }
            if (waited == WAIT_FAILED) {
                DWORD error = GetLastError();
                (void)CloseHandle(pump->thread);
                free(pump);
                return seal_win_status(error, raw_error);
            }
        }
    } else {
        DWORD waited = WaitForSingleObject(pump->thread, INFINITE);
        if (waited == WAIT_FAILED) {
            DWORD error = GetLastError();
            (void)CloseHandle(pump->thread);
            free(pump);
            return seal_win_status(error, raw_error);
        }
    }
    (void)CloseHandle(pump->thread);
    int32_t state = (int32_t)InterlockedCompareExchange(&pump->state, 0, 0);
    DWORD error = pump->write_error;
    LONG64 written = InterlockedCompareExchange64(&pump->written, 0, 0);
    free(pump);
    *out_written = written < 0 ? 0 : (size_t)written;
    if (state == SEAL_PROC_INPUT_STATE_RUNNING) {
        state = SEAL_PROC_INPUT_STATE_ERROR;
        if (error == 0) {
            error = ERROR_OPERATION_ABORTED;
        }
    }
    *out_state = state;
    if (state == SEAL_PROC_INPUT_STATE_ERROR) {
        return seal_win_status(error, raw_error);
    }
    seal_win_note_error(raw_error, 0);
    return 0;
}
