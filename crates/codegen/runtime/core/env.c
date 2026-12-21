/*
 * Process environment and argument primitives for the Seal runtime.
 *
 * Every function copies into a caller-provided buffer, so the runtime owns no
 * text and the standard library owns every allocation. The only allocation
 * here is the temporary NUL-terminated copy a POSIX environment write needs.
 *
 * The process environment is global state. A Seal program has no threads, so a
 * read never overlaps another read or a write; a program that calls into C
 * must keep that promise while a read is in progress.
 *
 * POSIX keeps the `argv` pointer the system passed to `main`; the array and
 * its strings stay valid for the whole process. Windows ignores the narrow
 * parameters of `main` and reads the wide command line instead, because the
 * narrow startup code re-encodes every argument with the ANSI code page and
 * would corrupt any character outside it.
 */

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
/* Strict C11 hides setenv and unsetenv without this request. */
#define _POSIX_C_SOURCE 200809L
#endif

#include "seal_rt.h"

#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <wchar.h>
#else
#include <signal.h>
/* The process environment table, as the C startup code leaves it. */
extern char **environ;
#endif

/*
 * Status codes, shared with the standard library. The header documents them
 * per function; the names here keep a code from being reused by mistake.
 */
#define SEAL_ARGS_COPIED 0
#define SEAL_ARGS_TRUNCATED 1

#define SEAL_GET_OK 0
#define SEAL_GET_ABSENT 1
#define SEAL_GET_TRUNCATED 2

#define SEAL_SET_OK 0
#define SEAL_SET_BAD_NAME 1
#define SEAL_SET_BAD_VALUE 2
#define SEAL_SET_FAILED 3

#define SEAL_REMOVE_OK 0
#define SEAL_REMOVE_ABSENT 1
#define SEAL_REMOVE_BAD_NAME 2
#define SEAL_REMOVE_FAILED 3

/* The recorded argument vector. It is written once by `seal_args_init`. */
static int32_t seal_arguments_count;
static const char *const *seal_arguments;

void seal_args_init(int32_t argc, char **argv) {
#if defined(_WIN32)
    /* The narrow parameters are unusable for exact text; see the file
     * comment. Windows reads the command line on every call instead. */
    (void)argc;
    (void)argv;
    seal_arguments_count = 0;
    seal_arguments = NULL;
#else
    /* A broken stdout or child pipe is reported as EPIPE by the I/O and
     * process APIs instead of terminating the program with SIGPIPE. Child
     * setup restores the default disposition before exec. */
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = SIG_IGN;
    sigemptyset(&action.sa_mask);
    (void)sigaction(SIGPIPE, &action, NULL);
    if (argc < 0 || argv == NULL) {
        seal_arguments_count = 0;
        seal_arguments = NULL;
        return;
    }
    seal_arguments_count = argc;
    seal_arguments = (const char *const *)argv;
#endif
}

#if defined(_WIN32)

/* Returns the UTF-8 size of `wide`, or -1 when the conversion fails. The
 * system call reports failure as zero, which also describes empty text. */
static int32_t seal_wide_length(const wchar_t *wide, int wide_length,
                                size_t *length) {
    int needed = WideCharToMultiByte(CP_UTF8, 0, wide, wide_length, NULL, 0,
                                     NULL, NULL);
    if (needed == 0 && wide_length != 0) {
        return -1;
    }
    *length = (size_t)needed;
    return 0;
}

/* Writes exactly `size` UTF-8 bytes for `wide`, which the caller measured.
 * Unpaired surrogates become U+FFFD, the only total form of the conversion. */
static int32_t seal_wide_emit(const wchar_t *wide, int wide_length,
                              uint8_t *destination, size_t size) {
    if (size == 0) {
        return 0;
    }
    if (size > (size_t)INT32_MAX) {
        return -1;
    }
    int written = WideCharToMultiByte(CP_UTF8, 0, wide, wide_length,
                                      (char *)destination, (int)size, NULL,
                                      NULL);
    return written == (int)size ? 0 : -1;
}

/* Returns a NUL-terminated UTF-16 copy of `text`, or NULL when the text is not
 * valid UTF-8 or cannot be allocated. The caller releases it with `free`. */
static wchar_t *seal_wide_copy(const uint8_t *text, size_t length) {
    if (length == 0) {
        wchar_t *empty = (wchar_t *)malloc(sizeof(wchar_t));
        if (empty != NULL) {
            empty[0] = L'\0';
        }
        return empty;
    }
    if (text == NULL || length > (size_t)INT32_MAX) {
        return NULL;
    }
    int wide_length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                                          (const char *)text, (int)length,
                                          NULL, 0);
    if (wide_length <= 0) {
        return NULL;
    }
    wchar_t *wide =
        (wchar_t *)malloc(((size_t)wide_length + 1) * sizeof(wchar_t));
    if (wide == NULL) {
        return NULL;
    }
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)text,
                            (int)length, wide, wide_length) != wide_length) {
        free(wide);
        return NULL;
    }
    wide[wide_length] = L'\0';
    return wide;
}

int32_t seal_args_block(uint8_t *buffer, size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    wchar_t **arguments = NULL;
    int count = 0;
    wchar_t *command_line = GetCommandLineW();
    if (command_line != NULL) {
        arguments = CommandLineToArgvW(command_line, &count);
    }
    if (arguments == NULL || count < 0) {
        if (arguments != NULL) {
            LocalFree(arguments);
        }
        return -1;
    }
    /* The block is copied in one measured pass, so a short buffer leaves the
     * caller's memory untouched. */
    size_t total = 0;
    for (size_t index = 0; index < (size_t)count; index++) {
        size_t argument_length = 0;
        if (seal_wide_length(arguments[index],
                             (int)wcslen(arguments[index]),
                             &argument_length) != 0) {
            LocalFree(arguments);
            return -1;
        }
        total += argument_length + 1;
    }
    if (total > capacity || (total != 0 && buffer == NULL)) {
        LocalFree(arguments);
        *length = total;
        return SEAL_ARGS_TRUNCATED;
    }
    size_t offset = 0;
    for (size_t index = 0; index < (size_t)count; index++) {
        int wide_length = (int)wcslen(arguments[index]);
        size_t argument_length = 0;
        if (seal_wide_length(arguments[index], wide_length, &argument_length) !=
                0 ||
            seal_wide_emit(arguments[index], wide_length, buffer + offset,
                           argument_length) != 0) {
            LocalFree(arguments);
            return -1;
        }
        offset += argument_length;
        buffer[offset] = 0;
        offset += 1;
    }
    LocalFree(arguments);
    *length = total;
    return SEAL_ARGS_COPIED;
}

int32_t seal_env_get(const uint8_t *name, size_t name_length, uint8_t *buffer,
                     size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    *length = 0;
    if (name == NULL || name_length == 0 ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_GET_ABSENT;
    }
    wchar_t *wide_name = seal_wide_copy(name, name_length);
    if (wide_name == NULL) {
        return -1;
    }
    const wchar_t *value = _wgetenv(wide_name);
    free(wide_name);
    if (value == NULL) {
        return SEAL_GET_ABSENT;
    }
    int wide_length = (int)wcslen(value);
    size_t value_length = 0;
    if (seal_wide_length(value, wide_length, &value_length) != 0) {
        return -1;
    }
    if (value_length > capacity || (value_length != 0 && buffer == NULL)) {
        *length = value_length;
        return SEAL_GET_TRUNCATED;
    }
    if (seal_wide_emit(value, wide_length, buffer, value_length) != 0) {
        return -1;
    }
    *length = value_length;
    return 0;
}

int32_t seal_env_block(uint8_t *buffer, size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    wchar_t *block = GetEnvironmentStringsW();
    if (block == NULL) {
        return -1;
    }
    const wchar_t *entry = block;
    size_t total = 0;
    while (*entry != L'\0') {
        int wide_length = (int)wcslen(entry);
        if (entry[0] != L'=' && wcschr(entry, L'=') != NULL) {
            size_t entry_length = 0;
            if (seal_wide_length(entry, wide_length, &entry_length) != 0) {
                FreeEnvironmentStringsW(block);
                return -1;
            }
            total += entry_length + 1;
        }
        entry += wide_length + 1;
    }
    if (total > capacity || (total != 0 && buffer == NULL)) {
        FreeEnvironmentStringsW(block);
        *length = total;
        return SEAL_ARGS_TRUNCATED;
    }
    entry = block;
    size_t offset = 0;
    while (*entry != L'\0') {
        int wide_length = (int)wcslen(entry);
        if (entry[0] != L'=' && wcschr(entry, L'=') != NULL) {
            size_t entry_length = 0;
            if (seal_wide_length(entry, wide_length, &entry_length) != 0 ||
                seal_wide_emit(entry, wide_length, buffer + offset,
                               entry_length) != 0) {
                FreeEnvironmentStringsW(block);
                return -1;
            }
            offset += entry_length;
            buffer[offset] = 0;
            offset += 1;
        }
        entry += wide_length + 1;
    }
    FreeEnvironmentStringsW(block);
    *length = total;
    return SEAL_ARGS_COPIED;
}

int32_t seal_env_set(const uint8_t *name, size_t name_length,
                     const uint8_t *value, size_t value_length) {
    if (name == NULL || name_length == 0 ||
        memchr(name, '=', name_length) != NULL ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_SET_BAD_NAME;
    }
    if (value_length != 0 &&
        (value == NULL || memchr(value, 0, value_length) != NULL)) {
        return SEAL_SET_BAD_VALUE;
    }
    wchar_t *wide_name = seal_wide_copy(name, name_length);
    wchar_t *wide_value = seal_wide_copy(value, value_length);
    if (wide_name == NULL || wide_value == NULL) {
        free(wide_name);
        free(wide_value);
        return SEAL_SET_FAILED;
    }
    int status = _wputenv_s(wide_name, wide_value);
    free(wide_name);
    free(wide_value);
    return status == 0 ? SEAL_SET_OK : SEAL_SET_FAILED;
}

int32_t seal_env_remove(const uint8_t *name, size_t name_length) {
    if (name == NULL || name_length == 0 ||
        memchr(name, '=', name_length) != NULL ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_REMOVE_BAD_NAME;
    }
    wchar_t *wide_name = seal_wide_copy(name, name_length);
    if (wide_name == NULL) {
        return SEAL_REMOVE_FAILED;
    }
    int present = _wgetenv(wide_name) != NULL;
    int status = present ? _wputenv_s(wide_name, L"") : 0;
    free(wide_name);
    if (!present) {
        return SEAL_REMOVE_ABSENT;
    }
    return status == 0 ? SEAL_REMOVE_OK : SEAL_REMOVE_FAILED;
}

#else

int32_t seal_args_block(uint8_t *buffer, size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    size_t total = 0;
    for (size_t index = 0; index < (size_t)seal_arguments_count; index++) {
        const char *argument = seal_arguments[index];
        total += (argument != NULL ? strlen(argument) : 0) + 1;
    }
    if (total > capacity || (total != 0 && buffer == NULL)) {
        *length = total;
        return SEAL_ARGS_TRUNCATED;
    }
    size_t offset = 0;
    for (size_t index = 0; index < (size_t)seal_arguments_count; index++) {
        const char *argument = seal_arguments[index];
        size_t argument_length = argument != NULL ? strlen(argument) : 0;
        if (argument_length != 0) {
            memcpy(buffer + offset, argument, argument_length);
        }
        offset += argument_length;
        buffer[offset] = 0;
        offset += 1;
    }
    *length = total;
    return SEAL_ARGS_COPIED;
}

/* Returns whether an entry names a variable: it has text, a name part, and an
 * assignment separator. */
static int seal_entry_names_variable(const char *entry) {
    return entry[0] != '\0' && entry[0] != '=' && strchr(entry, '=') != NULL;
}

/* Finds `name` in the environment table and reports its value. Returns 1 when
 * the name is present and 0 otherwise. The comparison never reads past the
 * end of an entry. */
static int seal_env_find(const uint8_t *name, size_t name_length,
                         const char **value, size_t *value_length) {
    for (char **entry = environ; entry != NULL && *entry != NULL; entry++) {
        const char *text = *entry;
        size_t text_length = strlen(text);
        if (text_length <= name_length) {
            continue;
        }
        if (text[name_length] != '=') {
            continue;
        }
        if (memcmp(text, name, name_length) != 0) {
            continue;
        }
        *value = text + name_length + 1;
        *value_length = text_length - name_length - 1;
        return 1;
    }
    return 0;
}

/* Returns a NUL-terminated copy of `text`, or NULL when it cannot be
 * allocated. The caller releases it with `free`. */
static char *seal_terminated_copy(const uint8_t *text, size_t length) {
    if (length == SIZE_MAX) {
        return NULL;
    }
    char *copy = (char *)malloc(length + 1);
    if (copy == NULL) {
        return NULL;
    }
    if (length != 0) {
        memcpy(copy, text, length);
    }
    copy[length] = '\0';
    return copy;
}

int32_t seal_env_get(const uint8_t *name, size_t name_length, uint8_t *buffer,
                     size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    *length = 0;
    if (name == NULL || name_length == 0 ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_GET_ABSENT;
    }
    const char *value = NULL;
    size_t value_length = 0;
    if (!seal_env_find(name, name_length, &value, &value_length)) {
        return SEAL_GET_ABSENT;
    }
    if (value_length > capacity || (value_length != 0 && buffer == NULL)) {
        *length = value_length;
        return SEAL_GET_TRUNCATED;
    }
    if (value_length != 0) {
        memcpy(buffer, value, value_length);
    }
    *length = value_length;
    return 0;
}

int32_t seal_env_block(uint8_t *buffer, size_t capacity, size_t *length) {
    if (length == NULL) {
        return -1;
    }
    size_t total = 0;
    for (char **entry = environ; entry != NULL && *entry != NULL; entry++) {
        if (seal_entry_names_variable(*entry)) {
            total += strlen(*entry) + 1;
        }
    }
    if (total > capacity || (total != 0 && buffer == NULL)) {
        *length = total;
        return SEAL_ARGS_TRUNCATED;
    }
    size_t offset = 0;
    for (char **entry = environ; entry != NULL && *entry != NULL; entry++) {
        const char *text = *entry;
        if (!seal_entry_names_variable(text)) {
            continue;
        }
        size_t entry_length = strlen(text);
        memcpy(buffer + offset, text, entry_length);
        offset += entry_length;
        buffer[offset] = 0;
        offset += 1;
    }
    *length = total;
    return SEAL_ARGS_COPIED;
}

int32_t seal_env_set(const uint8_t *name, size_t name_length,
                     const uint8_t *value, size_t value_length) {
    if (name == NULL || name_length == 0 ||
        memchr(name, '=', name_length) != NULL ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_SET_BAD_NAME;
    }
    if (value_length != 0 &&
        (value == NULL || memchr(value, 0, value_length) != NULL)) {
        return SEAL_SET_BAD_VALUE;
    }
    char *terminated_name = seal_terminated_copy(name, name_length);
    char *terminated_value = seal_terminated_copy(value, value_length);
    if (terminated_name == NULL || terminated_value == NULL) {
        free(terminated_name);
        free(terminated_value);
        return SEAL_SET_FAILED;
    }
    int status = setenv(terminated_name, terminated_value, 1);
    free(terminated_name);
    free(terminated_value);
    return status == 0 ? SEAL_SET_OK : SEAL_SET_FAILED;
}

int32_t seal_env_remove(const uint8_t *name, size_t name_length) {
    if (name == NULL || name_length == 0 ||
        memchr(name, '=', name_length) != NULL ||
        memchr(name, 0, name_length) != NULL) {
        return SEAL_REMOVE_BAD_NAME;
    }
    const char *value = NULL;
    size_t value_length = 0;
    if (!seal_env_find(name, name_length, &value, &value_length)) {
        return SEAL_REMOVE_ABSENT;
    }
    char *terminated_name = seal_terminated_copy(name, name_length);
    if (terminated_name == NULL) {
        return SEAL_REMOVE_FAILED;
    }
    int status = unsetenv(terminated_name);
    free(terminated_name);
    return status == 0 ? SEAL_REMOVE_OK : SEAL_REMOVE_FAILED;
}

#endif
