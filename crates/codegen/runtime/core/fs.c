/*
 * Filesystem primitives for the Seal runtime, version 1.
 *
 * The public contract lives in `seal_rt.h`. Paths arrive as native bytes:
 * raw bytes on Unix and WTF-8 on Windows. Every operation copies into a
 * caller-owned buffer or returns an opaque owned handle. The runtime never
 * keeps a Seal pointer. Temporary path copies and directory iterator state
 * belong to the runtime and are released before returning or on close.
 *
 * Errors are reported as a stable category (SEAL_FS_KIND_*) plus the raw
 * operating-system code in an optional out-parameter. The category and the
 * library's ErrorKind use the same numbers; both tables must stay in sync.
 */

#if !defined(_WIN32) && !defined(_XOPEN_SOURCE)
#define _XOPEN_SOURCE 700
#endif

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#if defined(_WIN32) && !defined(_WIN32_WINNT)
#define _WIN32_WINNT 0x0600
#endif

#include "seal_rt.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wchar.h>

#ifndef SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE
#define SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE 0x2
#endif

#define SEAL_FILETIME_EPOCH 116444736000000000ULL

static void seal_fs_note_error(int32_t *raw_error, int32_t value) {
    if (raw_error != NULL) {
        *raw_error = value;
    }
}

static int32_t seal_fs_win_status(DWORD error, int32_t *raw_error) {
    seal_fs_note_error(raw_error, (int32_t)error);
    switch (error) {
    case ERROR_FILE_NOT_FOUND:
    case ERROR_PATH_NOT_FOUND:
    case ERROR_INVALID_DRIVE:
        return SEAL_FS_KIND_NOT_FOUND;
    case ERROR_ACCESS_DENIED:
    case ERROR_PRIVILEGE_NOT_HELD:
        return SEAL_FS_KIND_PERMISSION_DENIED;
    case ERROR_ALREADY_EXISTS:
    case ERROR_FILE_EXISTS:
        return SEAL_FS_KIND_ALREADY_EXISTS;
    case ERROR_INVALID_NAME:
    case ERROR_INVALID_PARAMETER:
    case ERROR_INVALID_DATA:
    case ERROR_BAD_PATHNAME:
    case ERROR_FILENAME_EXCED_RANGE:
        return SEAL_FS_KIND_INVALID_INPUT;
    case ERROR_SHARING_VIOLATION:
    case ERROR_LOCK_VIOLATION:
        return SEAL_FS_KIND_WOULD_BLOCK;
    case ERROR_DIR_NOT_EMPTY:
        return SEAL_FS_KIND_DIRECTORY_NOT_EMPTY;
    case ERROR_DIRECTORY:
        return SEAL_FS_KIND_NOT_DIRECTORY;
    case ERROR_WRITE_PROTECT:
        return SEAL_FS_KIND_READ_ONLY;
    case ERROR_DISK_FULL:
    case ERROR_HANDLE_DISK_FULL:
        return SEAL_FS_KIND_STORAGE_FULL;
    case ERROR_NOT_SAME_DEVICE:
        return SEAL_FS_KIND_CROSSES_DEVICES;
    case ERROR_FILE_TOO_LARGE:
        return SEAL_FS_KIND_FILE_TOO_LARGE;
    case ERROR_OPERATION_ABORTED:
        return SEAL_FS_KIND_INTERRUPTED;
    case ERROR_BROKEN_PIPE:
    case ERROR_HANDLE_EOF:
        return SEAL_FS_KIND_UNEXPECTED_EOF;
    case ERROR_NOT_SUPPORTED:
    case ERROR_INVALID_FUNCTION:
    case ERROR_CALL_NOT_IMPLEMENTED:
        return SEAL_FS_KIND_UNSUPPORTED;
    default:
        return SEAL_FS_KIND_OTHER;
    }
}

static HANDLE seal_win_handle(uint64_t value) {
    return (HANDLE)(uintptr_t)value;
}

static uint64_t seal_win_handle_value(HANDLE handle) {
    return (uint64_t)(uintptr_t)handle;
}

/* Decodes one WTF-8 sequence. Returns 0 on success and -1 on malformed input. */
static int seal_wtf8_decode(const uint8_t *text, size_t length, size_t *consumed,
                            uint32_t *code_point) {
    if (length == 0) {
        return -1;
    }
    uint8_t lead = text[0];
    uint32_t value;
    size_t width;
    if (lead < 0x80) {
        *code_point = lead;
        *consumed = 1;
        return 0;
    } else if (lead >= 0xc2 && lead <= 0xdf) {
        if (length < 2 || (text[1] & 0xc0) != 0x80) {
            return -1;
        }
        value = ((uint32_t)(lead & 0x1f) << 6) | (uint32_t)(text[1] & 0x3f);
        width = 2;
    } else if (lead >= 0xe0 && lead <= 0xef) {
        if (length < 3 || (text[1] & 0xc0) != 0x80 ||
            (text[2] & 0xc0) != 0x80) {
            return -1;
        }
        if (lead == 0xe0 && text[1] < 0xa0) {
            return -1;
        }
        /* ED A0..BF encodes UTF-16 surrogates, which WTF-8 preserves. */
        value = ((uint32_t)(lead & 0x0f) << 12) |
                ((uint32_t)(text[1] & 0x3f) << 6) |
                (uint32_t)(text[2] & 0x3f);
        width = 3;
    } else if (lead >= 0xf0 && lead <= 0xf4) {
        if (length < 4 || (text[1] & 0xc0) != 0x80 ||
            (text[2] & 0xc0) != 0x80 || (text[3] & 0xc0) != 0x80) {
            return -1;
        }
        if (lead == 0xf0 && text[1] < 0x90) {
            return -1;
        }
        if (lead == 0xf4 && text[1] > 0x8f) {
            return -1;
        }
        value = ((uint32_t)(lead & 0x07) << 18) |
                ((uint32_t)(text[1] & 0x3f) << 12) |
                ((uint32_t)(text[2] & 0x3f) << 6) |
                (uint32_t)(text[3] & 0x3f);
        width = 4;
    } else {
        return -1;
    }
    *code_point = value;
    *consumed = width;
    return 0;
}

/* Encodes one code point into WTF-8. Returns the width or 0 on invalid input. */
static size_t seal_wtf8_encode(uint32_t value, uint8_t *output) {
    if (value < 0x80) {
        if (output != NULL) {
            output[0] = (uint8_t)value;
        }
        return 1;
    } else if (value < 0x800) {
        if (output != NULL) {
            output[0] = (uint8_t)(0xc0 | (value >> 6));
            output[1] = (uint8_t)(0x80 | (value & 0x3f));
        }
        return 2;
    } else if (value <= 0xffff) {
        if (output != NULL) {
            output[0] = (uint8_t)(0xe0 | (value >> 12));
            output[1] = (uint8_t)(0x80 | ((value >> 6) & 0x3f));
            output[2] = (uint8_t)(0x80 | (value & 0x3f));
        }
        return 3;
    } else if (value <= 0x10ffff) {
        if (output != NULL) {
            output[0] = (uint8_t)(0xf0 | (value >> 18));
            output[1] = (uint8_t)(0x80 | ((value >> 12) & 0x3f));
            output[2] = (uint8_t)(0x80 | ((value >> 6) & 0x3f));
            output[3] = (uint8_t)(0x80 | (value & 0x3f));
        }
        return 4;
    }
    return 0;
}

/*
 * Converts UTF-16/WTF-16 code units to WTF-8. Unpaired surrogates become
 * their three-byte WTF-8 form; a paired surrogate becomes one four-byte
 * scalar. NUL is rejected because no path may contain it. With `output ==
 * NULL` the function only measures and stores the required size.
 */
static int32_t seal_wide_to_wtf8(const wchar_t *wide, size_t count,
                                 uint8_t *output, size_t capacity,
                                 size_t *out_length) {
    size_t needed = 0;
    size_t index = 0;
    while (index < count) {
        uint32_t code = (uint32_t)(wide[index] & 0xffff);
        if (code == 0) {
            return SEAL_FS_KIND_INVALID_INPUT;
        }
        size_t width;
        if (code >= 0xd800 && code <= 0xdbff && index + 1 < count) {
            uint32_t low = (uint32_t)(wide[index + 1] & 0xffff);
            if (low >= 0xdc00 && low <= 0xdfff) {
                code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                width = seal_wtf8_encode(code, NULL);
                if (output != NULL && needed + width <= capacity) {
                    (void)seal_wtf8_encode(code, output + needed);
                }
                needed += width;
                index += 2;
                continue;
            }
        }
        width = seal_wtf8_encode(code, NULL);
        if (width == 0) {
            return SEAL_FS_KIND_INVALID_DATA;
        }
        if (output != NULL && needed + width <= capacity) {
            (void)seal_wtf8_encode(code, output + needed);
        }
        needed += width;
        index += 1;
    }
    if (out_length != NULL) {
        *out_length = needed;
    }
    if (output == NULL) {
        return 0;
    }
    if (needed > capacity) {
        return -1;
    }
    return 0;
}

/*
 * Converts WTF-8 bytes to UTF-16 code units. A four-byte scalar becomes a
 * surrogate pair; a three-byte surrogate stays one code unit. NUL is rejected.
 * With `output == NULL` the function only measures.
 */
static int32_t seal_wtf8_to_wide(const uint8_t *text, size_t length,
                                 wchar_t *output, size_t capacity,
                                 size_t *out_count) {
    size_t needed = 0;
    size_t offset = 0;
    while (offset < length) {
        uint32_t code = 0;
        size_t consumed = 0;
        if (seal_wtf8_decode(text + offset, length - offset, &consumed,
                             &code) != 0) {
            return SEAL_FS_KIND_INVALID_DATA;
        }
        if (code == 0) {
            return SEAL_FS_KIND_INVALID_INPUT;
        }
        if (code <= 0xffff) {
            if (output != NULL && needed < capacity) {
                output[needed] = (wchar_t)code;
            }
            needed += 1;
        } else {
            uint32_t adjusted = code - 0x10000;
            if (output != NULL && needed < capacity) {
                output[needed] = (wchar_t)(0xd800 + (adjusted >> 10));
            }
            if (output != NULL && needed + 1 < capacity) {
                output[needed + 1] = (wchar_t)(0xdc00 + (adjusted & 0x3ff));
            }
            needed += 2;
        }
        offset += consumed;
    }
    if (out_count != NULL) {
        *out_count = needed;
    }
    if (output == NULL) {
        return 0;
    }
    if (needed > capacity) {
        return -1;
    }
    return 0;
}

/* Converts a path to a NUL-terminated wide string without extending it. */
static int32_t seal_win_raw_wide(const uint8_t *path, size_t length,
                                 wchar_t **out, int32_t *raw_error) {
    if (path == NULL && length != 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (length != 0 && memchr(path, 0, length) != NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    size_t count = 0;
    int32_t status = seal_wtf8_to_wide(path, length, NULL, 0, &count);
    if (status != 0) {
        return status;
    }
    if (count > (SIZE_MAX / sizeof(wchar_t)) - 1) {
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    wchar_t *wide =
        (wchar_t *)malloc((count + 1) * sizeof(wchar_t));
    if (wide == NULL) {
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    if (count != 0) {
        status = seal_wtf8_to_wide(path, length, wide, count, &count);
        if (status != 0) {
            free(wide);
            return status;
        }
    }
    wide[count] = L'\0';
    *out = wide;
    return 0;
}

static int seal_win_is_verbatim(const wchar_t *wide) {
    return wide[0] == L'\\' && wide[1] == L'\\' &&
           (wide[2] == L'?' || wide[2] == L'.') && wide[3] == L'\\';
}

/*
 * Converts a path to a NUL-terminated, extended-length, absolute wide path.
 * This makes long paths work on modern Windows and gives every operation the
 * same path form. An already-verbatim path is returned unchanged.
 */
static int32_t seal_win_extend_utf8_path(const uint8_t *path, size_t length,
                                         wchar_t **out,
                                         int32_t *raw_error) {
    wchar_t *raw = NULL;
    int32_t status = seal_win_raw_wide(path, length, &raw, raw_error);
    if (status != 0) {
        return status;
    }
    if (seal_win_is_verbatim(raw)) {
        *out = raw;
        return 0;
    }

    DWORD needed = GetFullPathNameW(raw, 0, NULL, NULL);
    if (needed == 0) {
        DWORD error = GetLastError();
        free(raw);
        return seal_fs_win_status(error, raw_error);
    }
    wchar_t *absolute = (wchar_t *)malloc((size_t)needed * sizeof(wchar_t));
    if (absolute == NULL) {
        free(raw);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    DWORD written = GetFullPathNameW(raw, needed, absolute, NULL);
    free(raw);
    if (written == 0 || written >= needed) {
        DWORD error = GetLastError();
        free(absolute);
        return seal_fs_win_status(error, raw_error);
    }

    size_t absolute_length = (size_t)written;
    const wchar_t *prefix = L"\\\\?\\";
    size_t prefix_length = 4;
    size_t skip = 0;
    if (absolute_length >= 2 && absolute[0] == L'\\' &&
        absolute[1] == L'\\') {
        prefix = L"\\\\?\\UNC\\";
        prefix_length = 8;
        skip = 2;
    }
    size_t remainder = absolute_length - skip;
    if (prefix_length > SIZE_MAX - remainder - 1) {
        free(absolute);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    wchar_t *extended =
        (wchar_t *)malloc((prefix_length + remainder + 1) * sizeof(wchar_t));
    if (extended == NULL) {
        free(absolute);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    memcpy(extended, prefix, prefix_length * sizeof(wchar_t));
    memcpy(extended + prefix_length, absolute + skip,
           remainder * sizeof(wchar_t));
    extended[prefix_length + remainder] = L'\0';
    free(absolute);
    *out = extended;
    return 0;
}

static int32_t seal_win_stat_handle(HANDLE handle, SealFsStat *stat,
                                    int32_t *raw_error) {
    BY_HANDLE_FILE_INFORMATION info;
    if (!GetFileInformationByHandle(handle, &info)) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    memset(stat, 0, sizeof(*stat));
    stat->size = ((uint64_t)info.nFileSizeHigh << 32) | info.nFileSizeLow;
    stat->mode = 0;
    stat->readonly =
        (info.dwFileAttributes & FILE_ATTRIBUTE_READONLY) != 0 ? 1 : 0;
    if ((info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
        stat->kind = SEAL_FS_TYPE_DIRECTORY;
    } else {
        stat->kind = SEAL_FS_TYPE_FILE;
    }
    FILE_ATTRIBUTE_TAG_INFO tag;
    if (GetFileInformationByHandleEx(handle, FileAttributeTagInfo, &tag,
                                     sizeof(tag))) {
        if ((tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 &&
            tag.ReparseTag == IO_REPARSE_TAG_SYMLINK) {
            stat->kind = SEAL_FS_TYPE_SYMLINK;
        }
    }
    uint64_t ticks = ((uint64_t)info.ftLastWriteTime.dwHighDateTime << 32) |
                     info.ftLastWriteTime.dwLowDateTime;
    if (ticks >= SEAL_FILETIME_EPOCH) {
        uint64_t since = ticks - SEAL_FILETIME_EPOCH;
        stat->modified_seconds = (int64_t)(since / 10000000ULL);
        stat->modified_nanos = (uint32_t)((since % 10000000ULL) * 100ULL);
        stat->has_modified = 1;
    }
    return 0;
}

int32_t seal_fs_v1_open(const uint8_t *path, size_t path_length,
                        uint32_t options, uint64_t *handle,
                        int32_t *raw_error) {
    if (handle == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *handle = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    int read = (options & SEAL_FS_OPEN_READ) != 0;
    int write = (options & SEAL_FS_OPEN_WRITE) != 0;
    int append = (options & SEAL_FS_OPEN_APPEND) != 0;
    int truncate = (options & SEAL_FS_OPEN_TRUNCATE) != 0;
    int create = (options & SEAL_FS_OPEN_CREATE) != 0;
    int create_new = (options & SEAL_FS_OPEN_CREATE_NEW) != 0;
    if ((!read && !write && !append) ||
        ((create || create_new || truncate) && !write && !append)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    DWORD access = 0;
    if (read) {
        access |= GENERIC_READ;
    }
    if (write) {
        access |= GENERIC_WRITE;
    }
    if (append) {
        access |= FILE_APPEND_DATA;
    }
    DWORD disposition;
    if (create_new) {
        disposition = CREATE_NEW;
    } else if (create && truncate) {
        disposition = CREATE_ALWAYS;
    } else if (create) {
        disposition = OPEN_ALWAYS;
    } else if (truncate) {
        disposition = TRUNCATE_EXISTING;
    } else {
        disposition = OPEN_EXISTING;
    }
    HANDLE file = CreateFileW(wide, access,
                              FILE_SHARE_READ | FILE_SHARE_WRITE |
                                  FILE_SHARE_DELETE,
                              NULL, disposition, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD error = GetLastError();
    free(wide);
    if (file == INVALID_HANDLE_VALUE) {
        return seal_fs_win_status(error, raw_error);
    }
    *handle = seal_win_handle_value(file);
    return 0;
}

int32_t seal_fs_v1_close_file(uint64_t handle, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (!CloseHandle(seal_win_handle(handle))) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_dup(uint64_t handle, uint64_t *duplicate,
                       int32_t *raw_error) {
    if (duplicate == NULL || handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *duplicate = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    HANDLE copy = INVALID_HANDLE_VALUE;
    if (!DuplicateHandle(GetCurrentProcess(), seal_win_handle(handle),
                         GetCurrentProcess(), &copy, 0, FALSE,
                         DUPLICATE_SAME_ACCESS)) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    *duplicate = seal_win_handle_value(copy);
    return 0;
}

int32_t seal_fs_v1_read(uint64_t handle, uint8_t *buffer, size_t capacity,
                        size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || handle == 0 ||
        (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (capacity == 0) {
        return 0;
    }
    DWORD chunk =
        capacity > (size_t)UINT32_MAX ? UINT32_MAX : (DWORD)capacity;
    DWORD read = 0;
    if (!ReadFile(seal_win_handle(handle), buffer, chunk, &read, NULL)) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    *out_length = (size_t)read;
    return 0;
}

int32_t seal_fs_v1_write(uint64_t handle, const uint8_t *buffer,
                         size_t length, size_t *written,
                         int32_t *raw_error) {
    if (written == NULL || handle == 0 || (buffer == NULL && length != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *written = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (length == 0) {
        return 0;
    }
    DWORD chunk = length > (size_t)UINT32_MAX ? UINT32_MAX : (DWORD)length;
    DWORD count = 0;
    if (!WriteFile(seal_win_handle(handle), buffer, chunk, &count, NULL)) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    *written = (size_t)count;
    return 0;
}

int32_t seal_fs_v1_seek(uint64_t handle, int64_t offset, int32_t whence,
                        uint64_t *position, int32_t *raw_error) {
    if (position == NULL || handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *position = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    DWORD method;
    switch (whence) {
    case SEAL_FS_SEEK_START:
        method = FILE_BEGIN;
        break;
    case SEAL_FS_SEEK_CURRENT:
        method = FILE_CURRENT;
        break;
    case SEAL_FS_SEEK_END:
        method = FILE_END;
        break;
    default:
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    LARGE_INTEGER distance;
    distance.QuadPart = offset;
    LARGE_INTEGER result;
    if (!SetFilePointerEx(seal_win_handle(handle), distance, &result,
                          method)) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    if (result.QuadPart < 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *position = (uint64_t)result.QuadPart;
    return 0;
}

int32_t seal_fs_v1_sync(uint64_t handle, int32_t data_only,
                        int32_t *raw_error) {
    (void)data_only;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (!FlushFileBuffers(seal_win_handle(handle))) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_set_len(uint64_t handle, uint64_t length,
                           int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (length > (uint64_t)INT64_MAX) {
        return SEAL_FS_KIND_FILE_TOO_LARGE;
    }
    FILE_END_OF_FILE_INFO info;
    info.EndOfFile.QuadPart = (LONGLONG)length;
    if (!SetFileInformationByHandle(seal_win_handle(handle),
                                     FileEndOfFileInfo, &info, sizeof(info))) {
        return seal_fs_win_status(GetLastError(), raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_file_stat(uint64_t handle, SealFsStat *stat,
                             int32_t *raw_error) {
    if (stat == NULL || handle == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    return seal_win_stat_handle(seal_win_handle(handle), stat, raw_error);
}

int32_t seal_fs_v1_stat(const uint8_t *path, size_t path_length,
                        int32_t follow, SealFsStat *stat,
                        int32_t *raw_error) {
    if (stat == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    DWORD flags = FILE_FLAG_BACKUP_SEMANTICS;
    if (!follow) {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    HANDLE handle = CreateFileW(wide, 0,
                                FILE_SHARE_READ | FILE_SHARE_WRITE |
                                    FILE_SHARE_DELETE,
                                NULL, OPEN_EXISTING, flags, NULL);
    DWORD error = GetLastError();
    free(wide);
    if (handle == INVALID_HANDLE_VALUE) {
        return seal_fs_win_status(error, raw_error);
    }
    status = seal_win_stat_handle(handle, stat, raw_error);
    CloseHandle(handle);
    return status;
}

typedef struct SealWinDirState {
    HANDLE find;
    int eof;
    int has_pending;
    WIN32_FIND_DATAW data;
} SealWinDirState;

int32_t seal_fs_v1_read_dir_open(const uint8_t *path, size_t path_length,
                                 uint64_t *iterator, int32_t *raw_error) {
    if (iterator == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *iterator = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    DWORD attributes = GetFileAttributesW(wide);
    if (attributes == INVALID_FILE_ATTRIBUTES ||
        (attributes & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        DWORD error = GetLastError();
        free(wide);
        if (attributes != INVALID_FILE_ATTRIBUTES) {
            return SEAL_FS_KIND_NOT_DIRECTORY;
        }
        return seal_fs_win_status(error, raw_error);
    }
    size_t length = wcslen(wide);
    int needs_separator = length != 0 && wide[length - 1] != L'\\' &&
                          wide[length - 1] != L'/';
    wchar_t *pattern = (wchar_t *)malloc(
        (length + (needs_separator ? 2 : 1) + 1) * sizeof(wchar_t));
    if (pattern == NULL) {
        free(wide);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    memcpy(pattern, wide, length * sizeof(wchar_t));
    size_t offset = length;
    if (needs_separator) {
        pattern[offset++] = L'\\';
    }
    pattern[offset++] = L'*';
    pattern[offset] = L'\0';
    free(wide);

    SealWinDirState *state =
        (SealWinDirState *)malloc(sizeof(SealWinDirState));
    if (state == NULL) {
        free(pattern);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    memset(state, 0, sizeof(*state));
    state->find = FindFirstFileW(pattern, &state->data);
    DWORD error = GetLastError();
    free(pattern);
    if (state->find == INVALID_HANDLE_VALUE) {
        if (error == ERROR_FILE_NOT_FOUND) {
            state->find = INVALID_HANDLE_VALUE;
            state->eof = 1;
            state->has_pending = 0;
            *iterator = (uint64_t)(uintptr_t)state;
            return 0;
        }
        free(state);
        return seal_fs_win_status(error, raw_error);
    }
    state->has_pending = 1;
    *iterator = (uint64_t)(uintptr_t)state;
    return 0;
}

int32_t seal_fs_v1_read_dir_next(uint64_t iterator, uint8_t *buffer,
                                 size_t capacity, size_t *out_length,
                                 int32_t *kind, int32_t *raw_error) {
    if (iterator == 0 || out_length == NULL || kind == NULL ||
        (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    *kind = SEAL_FS_TYPE_UNKNOWN;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    SealWinDirState *state = (SealWinDirState *)(uintptr_t)iterator;
    for (;;) {
        if (!state->has_pending) {
            if (state->eof) {
                return -2;
            }
            if (!FindNextFileW(state->find, &state->data)) {
                DWORD error = GetLastError();
                if (error == ERROR_NO_MORE_FILES) {
                    state->eof = 1;
                    return -2;
                }
                return seal_fs_win_status(error, raw_error);
            }
            state->has_pending = 1;
        }
        if (wcscmp(state->data.cFileName, L".") == 0 ||
            wcscmp(state->data.cFileName, L"..") == 0) {
            state->has_pending = 0;
            continue;
        }
        break;
    }
    size_t name_length = wcslen(state->data.cFileName);
    size_t needed = 0;
    int32_t status = seal_wide_to_wtf8(state->data.cFileName, name_length,
                                       NULL, 0, &needed);
    if (status != 0) {
        return status;
    }
    if (needed > capacity || (needed != 0 && buffer == NULL)) {
        *out_length = needed;
        return -1;
    }
    status = seal_wide_to_wtf8(state->data.cFileName, name_length, buffer,
                               capacity, &needed);
    if (status != 0) {
        return status;
    }
    *out_length = needed;
    DWORD attributes = state->data.dwFileAttributes;
    if ((attributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
        *kind = SEAL_FS_TYPE_DIRECTORY;
    } else if ((attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 &&
               state->data.dwReserved0 == IO_REPARSE_TAG_SYMLINK) {
        *kind = SEAL_FS_TYPE_SYMLINK;
    } else {
        *kind = SEAL_FS_TYPE_FILE;
    }
    state->has_pending = 0;
    return 0;
}

int32_t seal_fs_v1_read_dir_close(uint64_t iterator, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (iterator == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    SealWinDirState *state = (SealWinDirState *)(uintptr_t)iterator;
    int32_t status = 0;
    if (state->find != INVALID_HANDLE_VALUE && !FindClose(state->find)) {
        status = seal_fs_win_status(GetLastError(), raw_error);
    }
    free(state);
    return status;
}

int32_t seal_fs_v1_mkdir(const uint8_t *path, size_t path_length,
                         int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    BOOL ok = CreateDirectoryW(wide, NULL);
    DWORD error = GetLastError();
    free(wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_rmdir(const uint8_t *path, size_t path_length,
                         int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    BOOL ok = RemoveDirectoryW(wide);
    DWORD error = GetLastError();
    free(wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_remove_file(const uint8_t *path, size_t path_length,
                               int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    DWORD attributes = GetFileAttributesW(wide);
    if (attributes != INVALID_FILE_ATTRIBUTES &&
        (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
        free(wide);
        return SEAL_FS_KIND_IS_DIRECTORY;
    }
    BOOL ok = DeleteFileW(wide);
    DWORD error = GetLastError();
    free(wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_rename(const uint8_t *old_path, size_t old_length,
                          const uint8_t *new_path, size_t new_length,
                          int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *old_wide = NULL;
    wchar_t *new_wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(old_path, old_length, &old_wide, raw_error);
    if (status != 0) {
        return status;
    }
    status =
        seal_win_extend_utf8_path(new_path, new_length, &new_wide, raw_error);
    if (status != 0) {
        free(old_wide);
        return status;
    }
    BOOL ok = MoveFileExW(old_wide, new_wide, MOVEFILE_REPLACE_EXISTING);
    DWORD error = GetLastError();
    free(old_wide);
    free(new_wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_copy(const uint8_t *source, size_t source_length,
                        const uint8_t *destination,
                        size_t destination_length, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *source_wide = NULL;
    wchar_t *destination_wide = NULL;
    int32_t status = seal_win_extend_utf8_path(source, source_length,
                                               &source_wide, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_win_extend_utf8_path(destination, destination_length,
                                       &destination_wide, raw_error);
    if (status != 0) {
        free(source_wide);
        return status;
    }
    BOOL ok = CopyFileW(source_wide, destination_wide, FALSE);
    DWORD error = GetLastError();
    free(source_wide);
    free(destination_wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_hard_link(const uint8_t *target, size_t target_length,
                             const uint8_t *link, size_t link_length,
                             int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *target_wide = NULL;
    wchar_t *link_wide = NULL;
    int32_t status = seal_win_extend_utf8_path(target, target_length,
                                               &target_wide, raw_error);
    if (status != 0) {
        return status;
    }
    status =
        seal_win_extend_utf8_path(link, link_length, &link_wide, raw_error);
    if (status != 0) {
        free(target_wide);
        return status;
    }
    BOOL ok = CreateHardLinkW(link_wide, target_wide, NULL);
    DWORD error = GetLastError();
    free(target_wide);
    free(link_wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_symlink(const uint8_t *target, size_t target_length,
                           const uint8_t *link, size_t link_length,
                           int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *target_wide = NULL;
    wchar_t *link_wide = NULL;
    int32_t status =
        seal_win_raw_wide(target, target_length, &target_wide, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_win_raw_wide(link, link_length, &link_wide, raw_error);
    if (status != 0) {
        free(target_wide);
        return status;
    }
    DWORD flags = 0;
    wchar_t *check_wide = NULL;
    if (seal_win_extend_utf8_path(target, target_length, &check_wide,
                                  raw_error) == 0) {
        DWORD attributes = GetFileAttributesW(check_wide);
        if (attributes != INVALID_FILE_ATTRIBUTES &&
            (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            flags |= SYMBOLIC_LINK_FLAG_DIRECTORY;
        }
        free(check_wide);
    }
    BOOL ok = CreateSymbolicLinkW(
        link_wide, target_wide,
        flags | SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE);
    DWORD error = GetLastError();
    if (!ok && error == ERROR_INVALID_PARAMETER) {
        ok = CreateSymbolicLinkW(link_wide, target_wide, flags);
        error = GetLastError();
    }
    free(target_wide);
    free(link_wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_read_link(const uint8_t *path, size_t path_length,
                             uint8_t *buffer, size_t capacity,
                             size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    HANDLE handle = CreateFileW(
        wide, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    DWORD error = GetLastError();
    free(wide);
    if (handle == INVALID_HANDLE_VALUE) {
        return seal_fs_win_status(error, raw_error);
    }
    FILE_ATTRIBUTE_TAG_INFO tag;
    if (!GetFileInformationByHandleEx(handle, FileAttributeTagInfo, &tag,
                                      sizeof(tag))) {
        error = GetLastError();
        CloseHandle(handle);
        return seal_fs_win_status(error, raw_error);
    }
    if ((tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0 ||
        tag.ReparseTag != IO_REPARSE_TAG_SYMLINK) {
        CloseHandle(handle);
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    const size_t reparse_capacity = 16 * 1024;
    uint8_t *reparse = (uint8_t *)malloc(reparse_capacity);
    if (reparse == NULL) {
        CloseHandle(handle);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    DWORD returned = 0;
    BOOL ok = DeviceIoControl(handle, FSCTL_GET_REPARSE_POINT, NULL, 0,
                              reparse, (DWORD)reparse_capacity, &returned,
                              NULL);
    error = GetLastError();
    CloseHandle(handle);
    if (!ok) {
        free(reparse);
        return seal_fs_win_status(error, raw_error);
    }
    REPARSE_DATA_BUFFER *data = (REPARSE_DATA_BUFFER *)reparse;
    if (returned < sizeof(ULONG) * 2 ||
        data->ReparseTag != IO_REPARSE_TAG_SYMLINK) {
        free(reparse);
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    WORD name_offset = data->SymbolicLinkReparseBuffer.SubstituteNameOffset;
    WORD name_length = data->SymbolicLinkReparseBuffer.SubstituteNameLength;
    if (name_length == 0) {
        name_offset = data->SymbolicLinkReparseBuffer.PrintNameOffset;
        name_length = data->SymbolicLinkReparseBuffer.PrintNameLength;
    }
    const uint8_t *path_bytes =
        (const uint8_t *)data->SymbolicLinkReparseBuffer.PathBuffer;
    size_t base_offset = (size_t)(path_bytes - reparse);
    if (base_offset > returned ||
        (size_t)name_offset > returned - base_offset ||
        (size_t)name_length > returned - base_offset - (size_t)name_offset ||
        name_length % 2 != 0) {
        free(reparse);
        return SEAL_FS_KIND_INVALID_DATA;
    }
    const wchar_t *target =
        (const wchar_t *)(path_bytes + name_offset);
    size_t target_count = (size_t)name_length / 2;
    int strip_prefix = 0;
    int unc_prefix = 0;
    if (target_count >= 4 && target[0] == L'\\' && target[1] == L'?' &&
        target[2] == L'?' && target[3] == L'\\') {
        strip_prefix = 1;
        target += 4;
        target_count -= 4;
        if (target_count >= 4 && target[0] == L'U' && target[1] == L'N' &&
            target[2] == L'C' && target[3] == L'\\') {
            unc_prefix = 1;
            target += 4;
            target_count -= 4;
        }
    }
    size_t payload = 0;
    status = seal_wide_to_wtf8(target, target_count, NULL, 0, &payload);
    if (status != 0) {
        free(reparse);
        return status;
    }
    size_t prefix_bytes = unc_prefix ? 2 : 0;
    if (payload > SIZE_MAX - prefix_bytes) {
        free(reparse);
        return SEAL_FS_KIND_INVALID_DATA;
    }
    size_t needed = prefix_bytes + payload;
    if (needed > capacity || (needed != 0 && buffer == NULL)) {
        *out_length = needed;
        free(reparse);
        return -1;
    }
    size_t offset = 0;
    if (unc_prefix) {
        buffer[offset++] = '\\';
        buffer[offset++] = '\\';
    }
    if (payload != 0) {
        status = seal_wide_to_wtf8(target, target_count, buffer + offset,
                                   capacity - offset, &payload);
        if (status != 0) {
            free(reparse);
            return status;
        }
        offset += payload;
    }
    *out_length = offset;
    free(reparse);
    (void)strip_prefix;
    return 0;
}

int32_t seal_fs_v1_canonicalize(const uint8_t *path, size_t path_length,
                                uint8_t *buffer, size_t capacity,
                                size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    HANDLE handle = CreateFileW(
        wide, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, NULL);
    DWORD error = GetLastError();
    free(wide);
    if (handle == INVALID_HANDLE_VALUE) {
        return seal_fs_win_status(error, raw_error);
    }
    DWORD needed = GetFinalPathNameByHandleW(handle, NULL, 0, VOLUME_NAME_DOS);
    if (needed == 0) {
        error = GetLastError();
        CloseHandle(handle);
        return seal_fs_win_status(error, raw_error);
    }
    wchar_t *resolved =
        (wchar_t *)malloc((size_t)needed * sizeof(wchar_t));
    if (resolved == NULL) {
        CloseHandle(handle);
        seal_fs_note_error(raw_error, (int32_t)ERROR_OUTOFMEMORY);
        return SEAL_FS_KIND_OTHER;
    }
    DWORD written = GetFinalPathNameByHandleW(handle, resolved, needed,
                                              VOLUME_NAME_DOS);
    error = GetLastError();
    CloseHandle(handle);
    if (written == 0 || written >= needed) {
        free(resolved);
        return seal_fs_win_status(error, raw_error);
    }
    size_t size = 0;
    status = seal_wide_to_wtf8(resolved, (size_t)written, NULL, 0, &size);
    if (status != 0) {
        free(resolved);
        return status;
    }
    if (size > capacity || (size != 0 && buffer == NULL)) {
        *out_length = size;
        free(resolved);
        return -1;
    }
    status = seal_wide_to_wtf8(resolved, (size_t)written, buffer, capacity,
                               &size);
    free(resolved);
    if (status != 0) {
        return status;
    }
    *out_length = size;
    return 0;
}

int32_t seal_fs_v1_set_permissions(const uint8_t *path, size_t path_length,
                                   int32_t readonly, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    wchar_t *wide = NULL;
    int32_t status =
        seal_win_extend_utf8_path(path, path_length, &wide, raw_error);
    if (status != 0) {
        return status;
    }
    DWORD attributes = GetFileAttributesW(wide);
    if (attributes == INVALID_FILE_ATTRIBUTES) {
        DWORD error = GetLastError();
        free(wide);
        return seal_fs_win_status(error, raw_error);
    }
    if (readonly != 0) {
        attributes |= FILE_ATTRIBUTE_READONLY;
    } else {
        attributes &= ~FILE_ATTRIBUTE_READONLY;
    }
    BOOL ok = SetFileAttributesW(wide, attributes);
    DWORD error = GetLastError();
    free(wide);
    return ok ? 0 : seal_fs_win_status(error, raw_error);
}

int32_t seal_fs_v1_chmod(const uint8_t *path, size_t path_length,
                         uint32_t mode, int32_t *raw_error) {
    return seal_fs_v1_set_permissions(path, path_length,
                                      (mode & 0222u) == 0 ? 1 : 0,
                                      raw_error);
}

#else /* POSIX */

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

static void seal_fs_note_error(int32_t *raw_error, int32_t value) {
    if (raw_error != NULL) {
        *raw_error = value;
    }
}

static int32_t seal_fs_errno_status(int error, int32_t *raw_error) {
    seal_fs_note_error(raw_error, error);
    switch (error) {
    case ENOENT:
    case ENOTDIR:
        return error == ENOENT ? SEAL_FS_KIND_NOT_FOUND
                               : SEAL_FS_KIND_NOT_DIRECTORY;
    case EACCES:
    case EPERM:
        return SEAL_FS_KIND_PERMISSION_DENIED;
    case EEXIST:
        return SEAL_FS_KIND_ALREADY_EXISTS;
    case EINVAL:
    case ENAMETOOLONG:
    case ELOOP:
        return SEAL_FS_KIND_INVALID_INPUT;
    case EINTR:
        return SEAL_FS_KIND_INTERRUPTED;
    case EAGAIN:
#if defined(EWOULDBLOCK) && EWOULDBLOCK != EAGAIN
    case EWOULDBLOCK:
#endif
        return SEAL_FS_KIND_WOULD_BLOCK;
    case ENOTEMPTY:
        return SEAL_FS_KIND_DIRECTORY_NOT_EMPTY;
    case EISDIR:
        return SEAL_FS_KIND_IS_DIRECTORY;
    case EXDEV:
        return SEAL_FS_KIND_CROSSES_DEVICES;
    case EROFS:
        return SEAL_FS_KIND_READ_ONLY;
    case ENOSPC:
#if defined(EDQUOT)
    case EDQUOT:
#endif
        return SEAL_FS_KIND_STORAGE_FULL;
    case EFBIG:
        return SEAL_FS_KIND_FILE_TOO_LARGE;
    case ENOSYS:
    case EOPNOTSUPP:
#if defined(ENOTSUP) && ENOTSUP != EOPNOTSUPP
    case ENOTSUP:
#endif
        return SEAL_FS_KIND_UNSUPPORTED;
    default:
        return SEAL_FS_KIND_OTHER;
    }
}

/* Returns a NUL-terminated copy of the path bytes, or an error status. */
static int32_t seal_unix_path_copy(const uint8_t *path, size_t length,
                                   char **out, int32_t *raw_error) {
    if (path == NULL && length != 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (length != 0 && memchr(path, 0, length) != NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (length == SIZE_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    char *copy = (char *)malloc(length + 1);
    if (copy == NULL) {
        seal_fs_note_error(raw_error, ENOMEM);
        return SEAL_FS_KIND_OTHER;
    }
    if (length != 0) {
        memcpy(copy, path, length);
    }
    copy[length] = '\0';
    *out = copy;
    return 0;
}

static int32_t seal_unix_kind(mode_t mode) {
    if (S_ISREG(mode)) {
        return SEAL_FS_TYPE_FILE;
    }
    if (S_ISDIR(mode)) {
        return SEAL_FS_TYPE_DIRECTORY;
    }
    if (S_ISLNK(mode)) {
        return SEAL_FS_TYPE_SYMLINK;
    }
    return SEAL_FS_TYPE_OTHER;
}

static void seal_unix_fill_stat(const struct stat *info, SealFsStat *stat) {
    memset(stat, 0, sizeof(*stat));
    stat->size = info->st_size >= 0 ? (uint64_t)info->st_size : 0;
    stat->mode = (uint32_t)info->st_mode;
    stat->kind = seal_unix_kind(info->st_mode);
    stat->readonly = ((info->st_mode & 0222) == 0) ? 1 : 0;
#if defined(__APPLE__) || defined(__FreeBSD__)
    const struct timespec *stamp = &info->st_mtimespec;
#else
    const struct timespec *stamp = &info->st_mtim;
#endif
    if (stamp->tv_sec >= 0) {
        stat->modified_seconds = (int64_t)stamp->tv_sec;
        stat->modified_nanos = (uint32_t)stamp->tv_nsec;
        stat->has_modified = 1;
    }
}

int32_t seal_fs_v1_open(const uint8_t *path, size_t path_length,
                        uint32_t options, uint64_t *handle,
                        int32_t *raw_error) {
    if (handle == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *handle = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    int read = (options & SEAL_FS_OPEN_READ) != 0;
    int write = (options & SEAL_FS_OPEN_WRITE) != 0;
    int append = (options & SEAL_FS_OPEN_APPEND) != 0;
    int truncate = (options & SEAL_FS_OPEN_TRUNCATE) != 0;
    int create = (options & SEAL_FS_OPEN_CREATE) != 0;
    int create_new = (options & SEAL_FS_OPEN_CREATE_NEW) != 0;
    if ((!read && !write && !append) ||
        ((create || create_new || truncate) && !write && !append)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    int flags = 0;
    if (read && (write || append)) {
        flags = O_RDWR;
    } else if (read) {
        flags = O_RDONLY;
    } else {
        flags = O_WRONLY;
    }
    if (append) {
        flags |= O_APPEND;
    }
    if (truncate) {
        flags |= O_TRUNC;
    }
    if (create_new) {
        flags |= O_CREAT | O_EXCL;
    } else if (create) {
        flags |= O_CREAT;
    }
#if defined(O_CLOEXEC)
    flags |= O_CLOEXEC;
#endif
    int fd = open(copy, flags, (mode_t)0666);
    int error = errno;
    free(copy);
    if (fd < 0) {
        return seal_fs_errno_status(error, raw_error);
    }
    *handle = (uint64_t)(uint32_t)fd;
    return 0;
}

int32_t seal_fs_v1_close_file(uint64_t handle, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (close((int)handle) != 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_dup(uint64_t handle, uint64_t *duplicate,
                       int32_t *raw_error) {
    if (duplicate == NULL || handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *duplicate = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
#if defined(F_DUPFD_CLOEXEC)
    int fd = fcntl((int)handle, F_DUPFD_CLOEXEC, 0);
#else
    int fd = dup((int)handle);
#endif
    if (fd < 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    *duplicate = (uint64_t)(uint32_t)fd;
    return 0;
}

int32_t seal_fs_v1_read(uint64_t handle, uint8_t *buffer, size_t capacity,
                        size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || handle > (uint64_t)INT32_MAX ||
        (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (capacity == 0) {
        return 0;
    }
    size_t limit = capacity;
    if (limit > (size_t)0x7ffff000) {
        limit = (size_t)0x7ffff000;
    }
    ssize_t count;
    do {
        count = read((int)handle, buffer, limit);
    } while (count < 0 && errno == EINTR);
    if (count < 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    *out_length = (size_t)count;
    return 0;
}

int32_t seal_fs_v1_write(uint64_t handle, const uint8_t *buffer,
                         size_t length, size_t *written,
                         int32_t *raw_error) {
    if (written == NULL || handle > (uint64_t)INT32_MAX ||
        (buffer == NULL && length != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *written = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (length == 0) {
        return 0;
    }
    size_t limit = length;
    if (limit > (size_t)0x7ffff000) {
        limit = (size_t)0x7ffff000;
    }
    ssize_t count;
    do {
        count = write((int)handle, buffer, limit);
    } while (count < 0 && errno == EINTR);
    if (count < 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    *written = (size_t)count;
    return 0;
}

int32_t seal_fs_v1_seek(uint64_t handle, int64_t offset, int32_t whence,
                        uint64_t *position, int32_t *raw_error) {
    if (position == NULL || handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *position = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    int origin;
    switch (whence) {
    case SEAL_FS_SEEK_START:
        origin = SEEK_SET;
        break;
    case SEAL_FS_SEEK_CURRENT:
        origin = SEEK_CUR;
        break;
    case SEAL_FS_SEEK_END:
        origin = SEEK_END;
        break;
    default:
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    off_t result = lseek((int)handle, (off_t)offset, origin);
    if (result < 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    *position = (uint64_t)result;
    return 0;
}

int32_t seal_fs_v1_sync(uint64_t handle, int32_t data_only,
                        int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    int status;
#if defined(_POSIX_SYNCHRONIZED_IO) && _POSIX_SYNCHRONIZED_IO > 0
    if (data_only != 0) {
        status = fdatasync((int)handle);
    } else {
        status = fsync((int)handle);
    }
#else
    (void)data_only;
    status = fsync((int)handle);
#endif
    if (status != 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_set_len(uint64_t handle, uint64_t length,
                           int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (length > (uint64_t)INT64_MAX) {
        return SEAL_FS_KIND_FILE_TOO_LARGE;
    }
    if (ftruncate((int)handle, (off_t)length) != 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    return 0;
}

int32_t seal_fs_v1_file_stat(uint64_t handle, SealFsStat *stat,
                             int32_t *raw_error) {
    if (stat == NULL || handle > (uint64_t)INT32_MAX) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    struct stat info;
    if (fstat((int)handle, &info) != 0) {
        return seal_fs_errno_status(errno, raw_error);
    }
    seal_unix_fill_stat(&info, stat);
    return 0;
}

int32_t seal_fs_v1_stat(const uint8_t *path, size_t path_length,
                        int32_t follow, SealFsStat *out_stat,
                        int32_t *raw_error) {
    if (out_stat == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    struct stat info;
    int result = follow ? stat(copy, &info) : lstat(copy, &info);
    int error = errno;
    free(copy);
    if (result != 0) {
        return seal_fs_errno_status(error, raw_error);
    }
    seal_unix_fill_stat(&info, out_stat);
    return 0;
}

typedef struct SealUnixDirState {
    DIR *dir;
    int eof;
    int has_pending;
    uint8_t *pending;
    size_t pending_length;
    int32_t pending_kind;
} SealUnixDirState;

int32_t seal_fs_v1_read_dir_open(const uint8_t *path, size_t path_length,
                                 uint64_t *iterator, int32_t *raw_error) {
    if (iterator == NULL) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *iterator = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    DIR *dir = opendir(copy);
    int error = errno;
    free(copy);
    if (dir == NULL) {
        return seal_fs_errno_status(error, raw_error);
    }
    SealUnixDirState *state =
        (SealUnixDirState *)malloc(sizeof(SealUnixDirState));
    if (state == NULL) {
        closedir(dir);
        seal_fs_note_error(raw_error, ENOMEM);
        return SEAL_FS_KIND_OTHER;
    }
    memset(state, 0, sizeof(*state));
    state->dir = dir;
    *iterator = (uint64_t)(uintptr_t)state;
    return 0;
}

int32_t seal_fs_v1_read_dir_next(uint64_t iterator, uint8_t *buffer,
                                 size_t capacity, size_t *out_length,
                                 int32_t *kind, int32_t *raw_error) {
    if (iterator == 0 || out_length == NULL || kind == NULL ||
        (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    *kind = SEAL_FS_TYPE_UNKNOWN;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    SealUnixDirState *state = (SealUnixDirState *)(uintptr_t)iterator;
    while (!state->has_pending && !state->eof) {
        errno = 0;
        struct dirent *entry = readdir(state->dir);
        if (entry == NULL) {
            if (errno != 0) {
                return seal_fs_errno_status(errno, raw_error);
            }
            state->eof = 1;
            break;
        }
        const char *name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) {
            continue;
        }
        size_t name_length = strlen(name);
        uint8_t *pending = (uint8_t *)malloc(name_length == 0 ? 1 : name_length);
        if (pending == NULL) {
            seal_fs_note_error(raw_error, ENOMEM);
            return SEAL_FS_KIND_OTHER;
        }
        memcpy(pending, name, name_length);
        state->pending = pending;
        state->pending_length = name_length;
        state->has_pending = 1;
#if defined(DT_UNKNOWN)
        switch (entry->d_type) {
        case DT_REG:
            state->pending_kind = SEAL_FS_TYPE_FILE;
            break;
        case DT_DIR:
            state->pending_kind = SEAL_FS_TYPE_DIRECTORY;
            break;
        case DT_LNK:
            state->pending_kind = SEAL_FS_TYPE_SYMLINK;
            break;
        case DT_UNKNOWN:
            state->pending_kind = SEAL_FS_TYPE_UNKNOWN;
            break;
        default:
            state->pending_kind = SEAL_FS_TYPE_OTHER;
            break;
        }
#else
        state->pending_kind = SEAL_FS_TYPE_UNKNOWN;
#endif
    }
    if (!state->has_pending) {
        return -2;
    }
    if (state->pending_length > capacity ||
        (state->pending_length != 0 && buffer == NULL)) {
        *out_length = state->pending_length;
        return -1;
    }
    if (state->pending_length != 0) {
        memcpy(buffer, state->pending, state->pending_length);
    }
    *out_length = state->pending_length;
    *kind = state->pending_kind;
    free(state->pending);
    state->pending = NULL;
    state->pending_length = 0;
    state->has_pending = 0;
    return 0;
}

int32_t seal_fs_v1_read_dir_close(uint64_t iterator, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    if (iterator == 0) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    SealUnixDirState *state = (SealUnixDirState *)(uintptr_t)iterator;
    free(state->pending);
    int32_t status = 0;
    if (closedir(state->dir) != 0) {
        status = seal_fs_errno_status(errno, raw_error);
    }
    free(state);
    return status;
}

int32_t seal_fs_v1_mkdir(const uint8_t *path, size_t path_length,
                         int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    int result = mkdir(copy, (mode_t)0777);
    int error = errno;
    free(copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_rmdir(const uint8_t *path, size_t path_length,
                         int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    int result = rmdir(copy);
    int error = errno;
    free(copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_remove_file(const uint8_t *path, size_t path_length,
                               int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    int result = unlink(copy);
    int error = errno;
    free(copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_rename(const uint8_t *old_path, size_t old_length,
                          const uint8_t *new_path, size_t new_length,
                          int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *old_copy = NULL;
    char *new_copy = NULL;
    int32_t status =
        seal_unix_path_copy(old_path, old_length, &old_copy, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_unix_path_copy(new_path, new_length, &new_copy, raw_error);
    if (status != 0) {
        free(old_copy);
        return status;
    }
    int result = rename(old_copy, new_copy);
    int error = errno;
    free(old_copy);
    free(new_copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_copy(const uint8_t *source, size_t source_length,
                        const uint8_t *destination,
                        size_t destination_length, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *source_copy = NULL;
    char *destination_copy = NULL;
    int32_t status =
        seal_unix_path_copy(source, source_length, &source_copy, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_unix_path_copy(destination, destination_length,
                                 &destination_copy, raw_error);
    if (status != 0) {
        free(source_copy);
        return status;
    }
    int input = open(source_copy, O_RDONLY
#if defined(O_CLOEXEC)
                                         | O_CLOEXEC
#endif
    );
    if (input < 0) {
        int error = errno;
        free(source_copy);
        free(destination_copy);
        return seal_fs_errno_status(error, raw_error);
    }
    struct stat source_info;
    if (fstat(input, &source_info) != 0) {
        int error = errno;
        close(input);
        free(source_copy);
        free(destination_copy);
        return seal_fs_errno_status(error, raw_error);
    }
    struct stat destination_info;
    if (stat(destination_copy, &destination_info) == 0 &&
        destination_info.st_dev == source_info.st_dev &&
        destination_info.st_ino == source_info.st_ino) {
        close(input);
        free(source_copy);
        free(destination_copy);
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    int output = open(destination_copy, O_WRONLY | O_CREAT | O_TRUNC
#if defined(O_CLOEXEC)
                                              | O_CLOEXEC
#endif
                      ,
                      (mode_t)0666);
    if (output < 0) {
        int error = errno;
        close(input);
        free(source_copy);
        free(destination_copy);
        return seal_fs_errno_status(error, raw_error);
    }
    int32_t result = 0;
    uint8_t buffer[8192];
    for (;;) {
        ssize_t count;
        do {
            count = read(input, buffer, sizeof(buffer));
        } while (count < 0 && errno == EINTR);
        if (count == 0) {
            break;
        }
        if (count < 0) {
            result = seal_fs_errno_status(errno, raw_error);
            break;
        }
        size_t offset = 0;
        while (offset < (size_t)count) {
            ssize_t written;
            do {
                written = write(output, buffer + offset,
                                (size_t)count - offset);
            } while (written < 0 && errno == EINTR);
            if (written < 0) {
                result = seal_fs_errno_status(errno, raw_error);
                break;
            }
            if (written == 0) {
                result = SEAL_FS_KIND_WRITE_ZERO;
                break;
            }
            offset += (size_t)written;
        }
        if (result != 0) {
            break;
        }
    }
    if (result == 0) {
        (void)fchmod(output, source_info.st_mode & (mode_t)07777);
    }
    int close_error = 0;
    if (close(output) != 0) {
        close_error = errno;
    }
    close(input);
    if (result == 0 && close_error != 0) {
        result = seal_fs_errno_status(close_error, raw_error);
    }
    free(source_copy);
    free(destination_copy);
    return result;
}

int32_t seal_fs_v1_hard_link(const uint8_t *target, size_t target_length,
                             const uint8_t *link_path, size_t link_length,
                             int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *target_copy = NULL;
    char *link_copy = NULL;
    int32_t status =
        seal_unix_path_copy(target, target_length, &target_copy, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_unix_path_copy(link_path, link_length, &link_copy, raw_error);
    if (status != 0) {
        free(target_copy);
        return status;
    }
    int result = link(target_copy, link_copy);
    int error = errno;
    free(target_copy);
    free(link_copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_symlink(const uint8_t *target, size_t target_length,
                           const uint8_t *link_path, size_t link_length,
                           int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *target_copy = NULL;
    char *link_copy = NULL;
    int32_t status =
        seal_unix_path_copy(target, target_length, &target_copy, raw_error);
    if (status != 0) {
        return status;
    }
    status = seal_unix_path_copy(link_path, link_length, &link_copy, raw_error);
    if (status != 0) {
        free(target_copy);
        return status;
    }
    int result = symlink(target_copy, link_copy);
    int error = errno;
    free(target_copy);
    free(link_copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_read_link(const uint8_t *path, size_t path_length,
                             uint8_t *buffer, size_t capacity,
                             size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    size_t size = 256;
    for (;;) {
        char *scratch = (char *)malloc(size);
        if (scratch == NULL) {
            free(copy);
            seal_fs_note_error(raw_error, ENOMEM);
            return SEAL_FS_KIND_OTHER;
        }
        ssize_t count = readlink(copy, scratch, size);
        if (count < 0) {
            int error = errno;
            free(scratch);
            free(copy);
            return seal_fs_errno_status(error, raw_error);
        }
        if ((size_t)count == size) {
            free(scratch);
            if (size > SIZE_MAX / 2) {
                free(copy);
                return SEAL_FS_KIND_FILE_TOO_LARGE;
            }
            size *= 2;
            continue;
        }
        if ((size_t)count > capacity || ((size_t)count != 0 && buffer == NULL)) {
            *out_length = (size_t)count;
            free(scratch);
            free(copy);
            return -1;
        }
        if (count != 0) {
            memcpy(buffer, scratch, (size_t)count);
        }
        *out_length = (size_t)count;
        free(scratch);
        free(copy);
        return 0;
    }
}

int32_t seal_fs_v1_canonicalize(const uint8_t *path, size_t path_length,
                                uint8_t *buffer, size_t capacity,
                                size_t *out_length, int32_t *raw_error) {
    if (out_length == NULL || (buffer == NULL && capacity != 0)) {
        return SEAL_FS_KIND_INVALID_INPUT;
    }
    *out_length = 0;
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    char *resolved = realpath(copy, NULL);
    int error = errno;
    free(copy);
    if (resolved == NULL) {
        return seal_fs_errno_status(error, raw_error);
    }
    size_t length = strlen(resolved);
    if (length > capacity || (length != 0 && buffer == NULL)) {
        *out_length = length;
        free(resolved);
        return -1;
    }
    if (length != 0) {
        memcpy(buffer, resolved, length);
    }
    *out_length = length;
    free(resolved);
    return 0;
}

int32_t seal_fs_v1_set_permissions(const uint8_t *path, size_t path_length,
                                   int32_t readonly, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    struct stat info;
    if (stat(copy, &info) != 0) {
        int error = errno;
        free(copy);
        return seal_fs_errno_status(error, raw_error);
    }
    mode_t mode = info.st_mode;
    if (readonly != 0) {
        mode &= ~(mode_t)0222;
    } else {
        mode |= (mode_t)0200;
    }
    int result = chmod(copy, mode);
    int error = errno;
    free(copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

int32_t seal_fs_v1_chmod(const uint8_t *path, size_t path_length,
                         uint32_t mode, int32_t *raw_error) {
    if (raw_error != NULL) {
        *raw_error = 0;
    }
    char *copy = NULL;
    int32_t status = seal_unix_path_copy(path, path_length, &copy, raw_error);
    if (status != 0) {
        return status;
    }
    int result = chmod(copy, (mode_t)(mode & 07777u));
    int error = errno;
    free(copy);
    return result == 0 ? 0 : seal_fs_errno_status(error, raw_error);
}

#endif
