#if !defined(_WIN32) && !defined(_XOPEN_SOURCE)
#define _XOPEN_SOURCE 700
#endif

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

/*
 * Contract tests for the Seal process runtime ABI.
 *
 * The harness is linked against the embedded `seal_rt` archive. It acts both as
 * the parent test driver and as the child program by re-executing itself with a
 * mode argument. All spawns use direct executables, never a shell. The tests
 * cover exact argv/env/cwd transport, all stdio modes, pipe readiness,
 * wait/timeout, signals, process-group cleanup, detach, spawn failures, and
 * descriptor/handle cleanup.
 */

#include "seal_rt.h"

#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <wchar.h>
#include "wtf8.h"
#else
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
extern char **environ;
#endif

static int failures = 0;

static void check(int condition, const char *expression, const char *file,
                  int line) {
    if (!condition) {
        fprintf(stderr, "%s:%d: check failed: %s\n", file, line, expression);
        failures++;
    }
}

#define CHECK(expression) check((expression), #expression, __FILE__, __LINE__)

static void expect_bytes(const char *context, const uint8_t *actual,
                         size_t actual_length, const uint8_t *expected,
                         size_t expected_length) {
    int same = actual_length == expected_length &&
               (expected_length == 0 ||
                memcmp(actual, expected, expected_length) == 0);
    if (!same) {
        fprintf(stderr,
                "%s: byte mismatch (actual %zu bytes, expected %zu bytes)\n",
                context, actual_length, expected_length);
        size_t limit = actual_length < expected_length ? actual_length
                                                       : expected_length;
        for (size_t index = 0; index < limit; index++) {
            if (actual[index] != expected[index]) {
                fprintf(stderr,
                        "  first difference at offset %zu: actual 0x%02x, "
                        "expected 0x%02x\n",
                        index, (unsigned)actual[index],
                        (unsigned)expected[index]);
                break;
            }
        }
        failures++;
    }
}

static void *xmalloc(size_t size) {
    void *pointer = malloc(size == 0 ? 1 : size);
    if (pointer == NULL) {
        fprintf(stderr, "test harness allocation failed\n");
        exit(2);
    }
    return pointer;
}

#if defined(_WIN32)
static void *xcalloc(size_t count, size_t size) {
    void *pointer = calloc(count == 0 ? 1 : count, size == 0 ? 1 : size);
    if (pointer == NULL) {
        fprintf(stderr, "test harness allocation failed\n");
        exit(2);
    }
    return pointer;
}
#endif

static void *xrealloc(void *pointer, size_t size) {
    void *next = realloc(pointer, size == 0 ? 1 : size);
    if (next == NULL) {
        fprintf(stderr, "test harness allocation failed\n");
        exit(2);
    }
    return next;
}

static char *xstrdup(const char *text) {
    size_t length = strlen(text);
    char *copy = (char *)xmalloc(length + 1);
    memcpy(copy, text, length + 1);
    return copy;
}

typedef struct Buffer {
    uint8_t *data;
    size_t length;
    size_t capacity;
} Buffer;

static void buffer_clear(Buffer *buffer) {
    buffer->length = 0;
}

static void buffer_free(Buffer *buffer) {
    free(buffer->data);
    buffer->data = NULL;
    buffer->length = 0;
    buffer->capacity = 0;
}

static void buffer_reserve(Buffer *buffer, size_t extra) {
    if (extra > SIZE_MAX - buffer->length) {
        fprintf(stderr, "test buffer overflow\n");
        exit(2);
    }
    size_t needed = buffer->length + extra;
    if (needed <= buffer->capacity) {
        return;
    }
    size_t capacity = buffer->capacity == 0 ? 64 : buffer->capacity;
    while (capacity < needed) {
        if (capacity > SIZE_MAX / 2) {
            capacity = needed;
            break;
        }
        capacity *= 2;
    }
    buffer->data = (uint8_t *)xrealloc(buffer->data, capacity);
    buffer->capacity = capacity;
}

static void buffer_append(Buffer *buffer, const void *bytes, size_t length) {
    if (length == 0) {
        return;
    }
    buffer_reserve(buffer, length);
    memcpy(buffer->data + buffer->length, bytes, length);
    buffer->length += length;
}

static void buffer_append_u8(Buffer *buffer, uint8_t value) {
    buffer_append(buffer, &value, 1);
}

static void buffer_append_u32_le(Buffer *buffer, uint32_t value) {
    uint8_t bytes[4];
    bytes[0] = (uint8_t)(value & 0xffu);
    bytes[1] = (uint8_t)((value >> 8) & 0xffu);
    bytes[2] = (uint8_t)((value >> 16) & 0xffu);
    bytes[3] = (uint8_t)((value >> 24) & 0xffu);
    buffer_append(buffer, bytes, sizeof(bytes));
}

static void buffer_append_block_string(Buffer *buffer, const uint8_t *bytes,
                                       size_t length) {
    buffer_append(buffer, bytes, length);
    buffer_append_u8(buffer, 0);
}

typedef struct ArgsBuilder {
    Buffer block;
    uint32_t count;
} ArgsBuilder;

static void args_reset(ArgsBuilder *args) {
    buffer_clear(&args->block);
    args->count = 0;
}

static void args_free(ArgsBuilder *args) {
    buffer_free(&args->block);
    args->count = 0;
}

static void args_add(ArgsBuilder *args, const void *bytes, size_t length) {
    buffer_append_block_string(&args->block, (const uint8_t *)bytes, length);
    args->count++;
}

static void args_add_str(ArgsBuilder *args, const char *text) {
    args_add(args, text, strlen(text));
}

typedef struct EnvBuilder {
    Buffer block;
    uint32_t count;
    uint32_t inherit;
} EnvBuilder;

static void env_reset(EnvBuilder *env) {
    buffer_clear(&env->block);
    env->count = 0;
    env->inherit = 1;
}

static void env_free(EnvBuilder *env) {
    buffer_free(&env->block);
    env->count = 0;
}

static void env_add_set(EnvBuilder *env, const void *name, size_t name_length,
                        const void *value, size_t value_length) {
    buffer_append_u32_le(&env->block, SEAL_PROC_ENV_SET);
    buffer_append_u32_le(&env->block, (uint32_t)name_length);
    buffer_append_u32_le(&env->block, (uint32_t)value_length);
    buffer_append(&env->block, name, name_length);
    buffer_append(&env->block, value, value_length);
    env->count++;
}

static void env_add_remove(EnvBuilder *env, const void *name,
                           size_t name_length) {
    buffer_append_u32_le(&env->block, SEAL_PROC_ENV_REMOVE);
    buffer_append_u32_le(&env->block, (uint32_t)name_length);
    buffer_append_u32_le(&env->block, 0);
    buffer_append(&env->block, name, name_length);
    env->count++;
}

static void env_add_set_str(EnvBuilder *env, const char *name,
                            const char *value) {
    env_add_set(env, name, strlen(name), value, strlen(value));
}

static void env_add_remove_str(EnvBuilder *env, const char *name) {
    env_add_remove(env, name, strlen(name));
}

/* Global invocation state shared by parent tests and child modes. */
static int harness_argc = 0;
static char **harness_argv = NULL;
static char *self_path = NULL;
static char temp_root[4096];

#if defined(_WIN32)
static char *wide_to_wtf8_alloc(const wchar_t *wide, size_t length,
                                size_t *out_length) {
    size_t needed = 0;
    if (seal_wide_to_wtf8(wide, length, NULL, 0, &needed) != 0) {
        return NULL;
    }
    uint8_t *bytes = (uint8_t *)xmalloc(needed + 1);
    if (needed != 0 &&
        seal_wide_to_wtf8(wide, length, bytes, needed, &needed) != 0) {
        free(bytes);
        return NULL;
    }
    bytes[needed] = 0;
    if (out_length != NULL) {
        *out_length = needed;
    }
    return (char *)bytes;
}

static wchar_t *wtf8_to_wide_alloc(const char *text, size_t *out_length) {
    size_t length = strlen(text);
    size_t count = 0;
    if (seal_wtf8_to_wide((const uint8_t *)text, length, NULL, 0, &count) !=
        0) {
        return NULL;
    }
    wchar_t *wide = (wchar_t *)xmalloc((count + 1) * sizeof(wchar_t));
    if (count != 0 &&
        seal_wtf8_to_wide((const uint8_t *)text, length, wide, count,
                          &count) != 0) {
        free(wide);
        return NULL;
    }
    wide[count] = L'\0';
    if (out_length != NULL) {
        *out_length = count;
    }
    return wide;
}

static void init_windows_arguments(void) {
    int count = 0;
    wchar_t **wide_argv = CommandLineToArgvW(GetCommandLineW(), &count);
    if (wide_argv == NULL || count < 0) {
        fprintf(stderr, "cannot read the Windows command line\n");
        exit(2);
    }
    harness_argc = count;
    harness_argv = (char **)xcalloc((size_t)count + 1, sizeof(char *));
    for (int index = 0; index < count; index++) {
        size_t length = 0;
        char *arg = wide_to_wtf8_alloc(wide_argv[index],
                                       wcslen(wide_argv[index]), &length);
        if (arg == NULL) {
            fprintf(stderr, "cannot convert an argument from UTF-16\n");
            exit(2);
        }
        harness_argv[index] = arg;
    }
    LocalFree(wide_argv);

    wchar_t module[4096];
    DWORD module_length = GetModuleFileNameW(NULL, module, 4096);
    if (module_length != 0 && module_length < 4096) {
        self_path = wide_to_wtf8_alloc(module, (size_t)module_length, NULL);
    }
    if (self_path == NULL && harness_argc > 0) {
        self_path = xstrdup(harness_argv[0]);
    }
    if (self_path == NULL) {
        self_path = xstrdup("process_test.exe");
    }
}
#else
static void init_posix_arguments(int argc, char **argv) {
    harness_argc = argc;
    harness_argv = argv;
    if (strchr(argv[0], '/') != NULL) {
        self_path = xstrdup(argv[0]);
    } else {
        char resolved[4096];
        ssize_t length = readlink("/proc/self/exe", resolved,
                                  sizeof(resolved) - 1);
        if (length > 0) {
            resolved[length] = '\0';
            self_path = xstrdup(resolved);
        } else {
            self_path = xstrdup(argv[0]);
        }
    }
}
#endif

static int write_stdout_all(const void *data, size_t length) {
    const uint8_t *bytes = (const uint8_t *)data;
    while (length > 0) {
        size_t chunk = length > 0x7ffff000u ? 0x7ffff000u : length;
        if (seal_write(1, bytes, chunk) != 0) {
            return -1;
        }
        bytes += chunk;
        length -= chunk;
    }
    return 0;
}

static int child_dump_argv(void) {
    for (int index = 0; index < harness_argc; index++) {
        const char *argument = harness_argv[index];
        size_t length = strlen(argument);
        if (length != 0 && write_stdout_all(argument, length) != 0) {
            return 1;
        }
        if (write_stdout_all("", 1) != 0) {
            return 1;
        }
    }
    return 0;
}

#if defined(_WIN32)
static int child_dump_env(void) {
    wchar_t *block = GetEnvironmentStringsW();
    if (block == NULL) {
        return 1;
    }
    const wchar_t *entry = block;
    int result = 0;
    while (*entry != L'\0') {
        size_t wide_length = wcslen(entry);
        size_t byte_length = 0;
        char *bytes = wide_to_wtf8_alloc(entry, wide_length, &byte_length);
        if (bytes == NULL) {
            result = 1;
            break;
        }
        if ((byte_length != 0 &&
             write_stdout_all(bytes, byte_length) != 0) ||
            write_stdout_all("", 1) != 0) {
            free(bytes);
            result = 1;
            break;
        }
        free(bytes);
        entry += wide_length + 1;
    }
    FreeEnvironmentStringsW(block);
    return result;
}

static int child_dump_cwd(void) {
    wchar_t buffer[4096];
    DWORD length = GetCurrentDirectoryW(4096, buffer);
    if (length == 0 || length >= 4096) {
        return 1;
    }
    size_t byte_length = 0;
    char *bytes = wide_to_wtf8_alloc(buffer, (size_t)length, &byte_length);
    if (bytes == NULL) {
        return 1;
    }
    int result = byte_length != 0 && write_stdout_all(bytes, byte_length) != 0
                     ? 1
                     : 0;
    free(bytes);
    return result;
}

static int child_echo_stdin(void) {
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    if (input == NULL || input == INVALID_HANDLE_VALUE) {
        return 1;
    }
    uint8_t buffer[4096];
    for (;;) {
        DWORD read = 0;
        if (!ReadFile(input, buffer, sizeof(buffer), &read, NULL)) {
            DWORD error = GetLastError();
            if (error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF) {
                return 0;
            }
            return 1;
        }
        if (read == 0) {
            return 0;
        }
        if (write_stdout_all(buffer, (size_t)read) != 0) {
            return 1;
        }
    }
}

static int child_spawn_descendant_exit(void) {
    size_t self_length = 0;
    wchar_t *self_wide = wtf8_to_wide_alloc(self_path, &self_length);
    if (self_wide == NULL) {
        return 1;
    }
    size_t command_length = self_length + 64;
    wchar_t *command = (wchar_t *)xcalloc(command_length, sizeof(wchar_t));
    int written =
        swprintf(command, command_length, L"\"%ls\" sleep 400", self_wide);
    free(self_wide);
    if (written < 0) {
        free(command);
        return 1;
    }
    STARTUPINFOW startup;
    memset(&startup, 0, sizeof(startup));
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION info;
    memset(&info, 0, sizeof(info));
    if (!CreateProcessW(NULL, command, NULL, NULL, TRUE, 0, NULL, NULL,
                        &startup, &info)) {
        free(command);
        return 1;
    }
    free(command);
    CloseHandle(info.hThread);
    CloseHandle(info.hProcess);
    return write_stdout_all("parent", 6);
}

static int child_grandchild(void) {
    size_t self_length = 0;
    wchar_t *self_wide = wtf8_to_wide_alloc(self_path, &self_length);
    if (self_wide == NULL) {
        return 1;
    }
    size_t command_length = self_length + 64;
    wchar_t *command = (wchar_t *)xcalloc(command_length, sizeof(wchar_t));
    int written = swprintf(command, command_length, L"\"%ls\" sleep 5000",
                           self_wide);
    free(self_wide);
    if (written < 0) {
        free(command);
        return 1;
    }
    STARTUPINFOW startup;
    memset(&startup, 0, sizeof(startup));
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION info;
    memset(&info, 0, sizeof(info));
    if (!CreateProcessW(NULL, command, NULL, NULL, FALSE, 0, NULL, NULL,
                        &startup, &info)) {
        free(command);
        return 1;
    }
    free(command);
    char text[64];
    int length = snprintf(text, sizeof(text), "%lu\n",
                          (unsigned long)info.dwProcessId);
    CloseHandle(info.hThread);
    CloseHandle(info.hProcess);
    if (length <= 0 || write_stdout_all(text, (size_t)length) != 0) {
        return 1;
    }
    Sleep(100000);
    return 0;
}
#else
static int child_dump_env(void) {
    if (environ == NULL) {
        return 0;
    }
    for (char **entry = environ; *entry != NULL; entry++) {
        size_t length = strlen(*entry);
        if ((length != 0 && write_stdout_all(*entry, length) != 0) ||
            write_stdout_all("", 1) != 0) {
            return 1;
        }
    }
    return 0;
}

static int child_dump_cwd(void) {
    char buffer[4096];
    if (getcwd(buffer, sizeof(buffer)) == NULL) {
        return 1;
    }
    size_t length = strlen(buffer);
    return length != 0 && write_stdout_all(buffer, length) != 0 ? 1 : 0;
}

static int child_echo_stdin(void) {
    uint8_t buffer[4096];
    for (;;) {
        ssize_t count = read(0, buffer, sizeof(buffer));
        if (count < 0) {
            if (errno == EINTR) {
                continue;
            }
            return 1;
        }
        if (count == 0) {
            return 0;
        }
        if (write_stdout_all(buffer, (size_t)count) != 0) {
            return 1;
        }
    }
}

static int child_grandchild(void) {
    pid_t pid = fork();
    if (pid < 0) {
        return 1;
    }
    if (pid == 0) {
        for (;;) {
            pause();
        }
    }
    char text[64];
    int length = snprintf(text, sizeof(text), "%ld\n", (long)pid);
    if (length <= 0 || write_stdout_all(text, (size_t)length) != 0) {
        return 1;
    }
    for (;;) {
        pause();
    }
}

static int child_spawn_descendant_exit(void) {
    pid_t pid = fork();
    if (pid < 0) {
        return 1;
    }
    if (pid == 0) {
        struct timespec pause = {0, 200000000L};
        while (nanosleep(&pause, &pause) != 0) {
            if (errno != EINTR) {
                _exit(1);
            }
        }
        (void)write_stdout_all("late", 4);
        _exit(0);
    }
    return write_stdout_all("parent", 6);
}
#endif

static int child_sleep(const char *text);

static int child_write_large(int argc, char **argv) {
    if (argc < 5) {
        return 2;
    }
    char *end = NULL;
    unsigned long out_chunks = strtoul(argv[2], &end, 10);
    if (end == argv[2] || *end != '\0') {
        return 2;
    }
    unsigned long err_chunks = strtoul(argv[3], &end, 10);
    if (end == argv[3] || *end != '\0') {
        return 2;
    }
    unsigned long chunk_size = strtoul(argv[4], &end, 10);
    if (end == argv[4] || *end != '\0' || chunk_size == 0 ||
        chunk_size > (1u << 20)) {
        return 2;
    }
    uint8_t *chunk = (uint8_t *)xmalloc((size_t)chunk_size);
    unsigned long rounds =
        out_chunks > err_chunks ? out_chunks : err_chunks;
    for (unsigned long round = 0; round < rounds; round++) {
        if (round < out_chunks) {
            for (size_t offset = 0; offset < (size_t)chunk_size; offset++) {
                chunk[offset] =
                    (uint8_t)((37u + round * 17u + offset) & 0xffu);
            }
            if (seal_write(1, chunk, (size_t)chunk_size) != 0) {
                free(chunk);
                return 1;
            }
        }
        if (round < err_chunks) {
            for (size_t offset = 0; offset < (size_t)chunk_size; offset++) {
                chunk[offset] =
                    (uint8_t)((74u + round * 17u + offset) & 0xffu);
            }
            if (seal_write(2, chunk, (size_t)chunk_size) != 0) {
                free(chunk);
                return 1;
            }
        }
    }
    free(chunk);
    if (argc >= 6) {
        return child_sleep(argv[5]);
    }
    return 0;
}

static int child_sleep(const char *text) {
    char *end = NULL;
    unsigned long milliseconds = strtoul(text, &end, 10);
    if (end == text || *end != '\0') {
        return 2;
    }
#if defined(_WIN32)
    unsigned long remaining = milliseconds;
    while (remaining > 0) {
        DWORD slice = remaining > 0x7fffffffu ? 0x7fffffffu
                                              : (DWORD)remaining;
        Sleep(slice);
        remaining -= slice;
    }
#else
    struct timespec request;
    request.tv_sec = (time_t)(milliseconds / 1000);
    request.tv_nsec = (long)((milliseconds % 1000) * 1000000);
    struct timespec remaining = request;
    while (nanosleep(&remaining, &remaining) != 0) {
        if (errno != EINTR) {
            return 1;
        }
    }
#endif
    return 0;
}

static int run_child(void) {
    if (harness_argc < 2) {
        return 0;
    }
    const char *mode = harness_argv[1];
    if (strcmp(mode, "dump-argv") == 0) {
        return child_dump_argv();
    }
    if (strcmp(mode, "dump-env") == 0) {
        return child_dump_env();
    }
    if (strcmp(mode, "dump-cwd") == 0) {
        return child_dump_cwd();
    }
    if (strcmp(mode, "echo-stdin") == 0) {
        return child_echo_stdin();
    }
    if (strcmp(mode, "write-large") == 0) {
        return child_write_large(harness_argc, harness_argv);
    }
    if (strcmp(mode, "exit-code") == 0) {
        if (harness_argc < 3) {
            return 2;
        }
        char *end = NULL;
        unsigned long value = strtoul(harness_argv[2], &end, 0);
        if (end == harness_argv[2] || *end != '\0') {
            return 2;
        }
        seal_exit((int32_t)value);
    }
    if (strcmp(mode, "sleep") == 0) {
        if (harness_argc < 3) {
            return 2;
        }
        return child_sleep(harness_argv[2]);
    }
    if (strcmp(mode, "grandchild") == 0) {
        return child_grandchild();
    }
    if (strcmp(mode, "spawn-descendant-exit") == 0) {
        return child_spawn_descendant_exit();
    }
    return 2;
}

/* ---------- Parent-side ABI helpers ---------- */

static void spec_init(SealProcSpawnSpec *spec) {
    memset(spec, 0, sizeof(*spec));
    spec->stdin_file = SEAL_PROC_NO_HANDLE;
    spec->stdout_file = SEAL_PROC_NO_HANDLE;
    spec->stderr_file = SEAL_PROC_NO_HANDLE;
    spec->env_inherit = 1;
    spec->stdin_mode = SEAL_PROC_STDIO_INHERIT;
    spec->stdout_mode = SEAL_PROC_STDIO_INHERIT;
    spec->stderr_mode = SEAL_PROC_STDIO_INHERIT;
}

static int32_t spawn_core(const void *program, size_t program_length,
                          ArgsBuilder *args, EnvBuilder *env, const void *cwd,
                          size_t cwd_length, int has_cwd, uint32_t stdin_mode,
                          uint64_t stdin_file, uint32_t stdout_mode,
                          uint64_t stdout_file, uint32_t stderr_mode,
                          uint64_t stderr_file, SealProcSpawned *out,
                          int32_t *raw_error) {
    SealProcSpawnSpec spec;
    spec_init(&spec);
    spec.program = (const uint8_t *)program;
    spec.program_length = program_length;
    if (args != NULL) {
        spec.arguments = args->count != 0 ? args->block.data : NULL;
        spec.arguments_length =
            args->count != 0 ? args->block.length : 0;
        spec.argument_count = args->count;
    }
    if (env != NULL) {
        spec.environment = env->count != 0 ? env->block.data : NULL;
        spec.environment_length =
            env->count != 0 ? env->block.length : 0;
        spec.environment_count = env->count;
        spec.env_inherit = env->inherit;
    }
    spec.cwd = (const uint8_t *)cwd;
    spec.cwd_length = has_cwd ? cwd_length : 0;
    spec.has_cwd = (uint32_t)(has_cwd ? 1 : 0);
    spec.stdin_mode = stdin_mode;
    spec.stdin_file = stdin_file;
    spec.stdout_mode = stdout_mode;
    spec.stdout_file = stdout_file;
    spec.stderr_mode = stderr_mode;
    spec.stderr_file = stderr_file;
    return seal_proc_v1_spawn(&spec, out, raw_error);
}

static int32_t spawn_self_mode_args(ArgsBuilder *args, EnvBuilder *env,
                                    SealProcSpawned *out, int32_t *raw_error) {
    return spawn_core(self_path, strlen(self_path), args, env, NULL, 0, 0,
                      SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                      SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                      SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE, out,
                      raw_error);
}

static int32_t spawn_self_capture(ArgsBuilder *args, EnvBuilder *env,
                                  SealProcSpawned *out, int32_t *raw_error) {
    return spawn_core(self_path, strlen(self_path), args, env, NULL, 0, 0,
                      SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                      SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                      SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, out,
                      raw_error);
}

static int wait_and_release(SealProcSpawned *spawned, int64_t timeout_seconds,
                            SealProcWait *wait, int32_t *raw_error) {
    int32_t status = seal_proc_v1_wait(spawned->process, timeout_seconds, 0,
                                       wait, raw_error);
    int result = status == 0 ? 0 : 1;
    if (status != 0) {
        CHECK(status == 0);
    }
    if (spawned->stdin_handle != SEAL_PROC_NO_HANDLE) {
        int32_t close_raw = 0;
        (void)seal_fs_v1_close_file(spawned->stdin_handle, &close_raw);
        spawned->stdin_handle = SEAL_PROC_NO_HANDLE;
    }
    if (spawned->stdout_handle != SEAL_PROC_NO_HANDLE) {
        int32_t close_raw = 0;
        (void)seal_fs_v1_close_file(spawned->stdout_handle, &close_raw);
        spawned->stdout_handle = SEAL_PROC_NO_HANDLE;
    }
    if (spawned->stderr_handle != SEAL_PROC_NO_HANDLE) {
        int32_t close_raw = 0;
        (void)seal_fs_v1_close_file(spawned->stderr_handle, &close_raw);
        spawned->stderr_handle = SEAL_PROC_NO_HANDLE;
    }
    if (spawned->process != 0) {
        int32_t release_raw = 0;
        int32_t release_status = seal_proc_v1_release(
            spawned->process, spawned->control, 0, &release_raw);
        if (release_status != 0) {
            CHECK(release_status == 0);
        }
        spawned->process = 0;
        spawned->control = 0;
    }
    return result;
}

static int close_pipe_checked(uint64_t *handle) {
    if (*handle == SEAL_PROC_NO_HANDLE) {
        return 0;
    }
    int32_t raw = 0;
    int32_t status = seal_fs_v1_close_file(*handle, &raw);
    if (status != 0) {
        fprintf(stderr, "pipe close failed: status %d raw %d\n", status, raw);
        failures++;
    }
    *handle = SEAL_PROC_NO_HANDLE;
    return status == 0 ? 0 : 1;
}

static int write_pipe_all(uint64_t handle, const uint8_t *data, size_t length) {
    while (length > 0) {
        size_t written = 0;
        int32_t raw = 0;
        int32_t status =
            seal_fs_v1_write(handle, data, length, &written, &raw);
        if (status == SEAL_PROC_KIND_INTERRUPTED) {
            continue;
        }
        if (status != 0 || written == 0) {
            return -1;
        }
        data += written;
        length -= written;
    }
    return 0;
}

static int read_some_ready(uint64_t handle, uint8_t *buffer, size_t capacity,
                           size_t *out_length) {
    *out_length = 0;
#if defined(_WIN32)
    HANDLE pipe = (HANDLE)(uintptr_t)handle;
    DWORD available = 0;
    if (!PeekNamedPipe(pipe, NULL, 0, NULL, &available, NULL)) {
        DWORD error = GetLastError();
        if (error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF ||
            error == ERROR_NO_DATA || error == ERROR_PIPE_NOT_CONNECTED) {
            return 0;
        }
        return -1;
    }
    if (available == 0) {
        return 0;
    }
    DWORD want = (DWORD)(available < capacity ? available : capacity);
    DWORD read = 0;
    if (!ReadFile(pipe, buffer, want, &read, NULL)) {
        DWORD error = GetLastError();
        if (error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF ||
            error == ERROR_NO_DATA || error == ERROR_PIPE_NOT_CONNECTED) {
            return 0;
        }
        return -1;
    }
    *out_length = (size_t)read;
    return 0;
#else
    int32_t raw = 0;
    int32_t status =
        seal_fs_v1_read(handle, buffer, capacity, out_length, &raw);
    while (status == SEAL_PROC_KIND_INTERRUPTED) {
        status = seal_fs_v1_read(handle, buffer, capacity, out_length, &raw);
    }
    if (status == 0) {
        return 0;
    }
    if (status == SEAL_PROC_KIND_UNEXPECTED_EOF) {
        *out_length = 0;
        return 0;
    }
    return -1;
#endif
}

/* Captures stdout/stderr until the child exits, drains buffered data, waits,
 * and releases process handles. Returns 0 when all steps succeed. */
static int drain_child_capture(SealProcSpawned *spawned, Buffer *out,
                               Buffer *err, int64_t timeout_seconds,
                               SealProcWait *wait, int32_t *raw_error) {
    uint64_t stdout_handle = spawned->stdout_handle;
    uint64_t stderr_handle = spawned->stderr_handle;
    spawned->stdout_handle = SEAL_PROC_NO_HANDLE;
    spawned->stderr_handle = SEAL_PROC_NO_HANDLE;
    if (spawned->stdin_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&spawned->stdin_handle);
    }
    int exited = 0;
    int result = 0;
    for (;;) {
        uint32_t events = 0;
        int32_t ready_raw = 0;
        int64_t ready_timeout = exited ? 0 : timeout_seconds;
        int32_t status = seal_proc_v1_ready(
            spawned->process, SEAL_PROC_NO_HANDLE, stdout_handle,
            stderr_handle, 0, ready_timeout, 0, &events, &ready_raw);
        if (status == 1) {
            if (exited) {
                break;
            }
            fprintf(stderr, "capture timed out waiting for child %u\n",
                    spawned->pid);
            failures++;
            result = 1;
            break;
        }
        if (status != 0) {
            fprintf(stderr, "ready failed: status %d raw %d\n", status,
                    ready_raw);
            failures++;
            result = 1;
            break;
        }
        if ((events & SEAL_PROC_EVENT_EXITED) != 0) {
            exited = 1;
        }
        int readable = 0;
        if ((events & SEAL_PROC_EVENT_STDOUT_READABLE) != 0 &&
            stdout_handle != SEAL_PROC_NO_HANDLE) {
            readable = 1;
            uint8_t chunk[65536];
            size_t length = 0;
            if (read_some_ready(stdout_handle, chunk, sizeof(chunk),
                                &length) != 0) {
                failures++;
                result = 1;
                break;
            }
            if (length == 0) {
                close_pipe_checked(&stdout_handle);
            } else {
                buffer_append(out, chunk, length);
            }
        }
        if ((events & SEAL_PROC_EVENT_STDERR_READABLE) != 0 &&
            stderr_handle != SEAL_PROC_NO_HANDLE) {
            readable = 1;
            uint8_t chunk[65536];
            size_t length = 0;
            if (read_some_ready(stderr_handle, chunk, sizeof(chunk),
                                &length) != 0) {
                failures++;
                result = 1;
                break;
            }
            if (length == 0) {
                close_pipe_checked(&stderr_handle);
            } else {
                buffer_append(err, chunk, length);
            }
        }
        if (exited && !readable) {
            break;
        }
    }
    if (result == 0) {
        int32_t wait_raw = 0;
        int32_t wait_status = seal_proc_v1_wait(
            spawned->process, -1, 0, wait, &wait_raw);
        if (wait_status != 0) {
            fprintf(stderr, "wait after capture failed: status %d raw %d\n",
                    wait_status, wait_raw);
            failures++;
            result = 1;
        } else if (raw_error != NULL) {
            *raw_error = wait_raw;
        }
    }
    if (stdout_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&stdout_handle);
    }
    if (stderr_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&stderr_handle);
    }
    if (spawned->process != 0) {
        if (result != 0) {
            int32_t kill_raw = 0;
            (void)seal_proc_v1_kill(
                spawned->process, spawned->process, 1, &kill_raw);
            int32_t wait_raw = 0;
            (void)seal_proc_v1_wait(spawned->process, -1, 0, wait,
                                    &wait_raw);
        }
        int32_t release_raw = 0;
        int32_t release_status = seal_proc_v1_release(
            spawned->process, spawned->control, 0, &release_raw);
        if (release_status != 0) {
            fprintf(stderr, "release failed: status %d raw %d\n",
                    release_status, release_raw);
            failures++;
        }
        spawned->process = 0;
        spawned->control = 0;
    }
    return result;
}

static int read_line_pipe(SealProcSpawned *spawned, char *buffer,
                          size_t capacity) {
    uint64_t handle = spawned->stdout_handle;
    spawned->stdout_handle = SEAL_PROC_NO_HANDLE;
    size_t used = 0;
    for (;;) {
        uint32_t events = 0;
        int32_t raw = 0;
        int32_t status = seal_proc_v1_ready(
            spawned->process, SEAL_PROC_NO_HANDLE, handle, SEAL_PROC_NO_HANDLE,
            0, 5, 0, &events, &raw);
        if (status != 0 || (events & SEAL_PROC_EVENT_STDOUT_READABLE) == 0) {
            close_pipe_checked(&handle);
            return -1;
        }
        uint8_t chunk[256];
        size_t length = 0;
        if (read_some_ready(handle, chunk, sizeof(chunk), &length) != 0 ||
            length == 0) {
            close_pipe_checked(&handle);
            return -1;
        }
        for (size_t index = 0; index < length; index++) {
            if (used + 1 < capacity) {
                buffer[used++] = (char)chunk[index];
            }
            if (chunk[index] == '\n') {
                buffer[used] = '\0';
                close_pipe_checked(&handle);
                return 0;
            }
        }
    }
}

static void fill_expected_chunks(Buffer *out, unsigned long chunks,
                                 unsigned long chunk_size, unsigned stream_tag) {
    buffer_clear(out);
    for (unsigned long chunk = 0; chunk < chunks; chunk++) {
        buffer_reserve(out, chunk_size);
        for (unsigned long offset = 0; offset < chunk_size; offset++) {
            out->data[out->length++] =
                (uint8_t)((stream_tag + chunk * 17u + offset) & 0xffu);
        }
    }
}

#if defined(_WIN32)
static int count_open_handles(void) {
    DWORD count = 0;
    if (!GetProcessHandleCount(GetCurrentProcess(), &count)) {
        return -1;
    }
    return (int)count;
}

static int process_is_alive(uint32_t pid, int *alive) {
    HANDLE handle = OpenProcess(SYNCHRONIZE, FALSE, (DWORD)pid);
    if (handle == NULL) {
        DWORD error = GetLastError();
        if (error == ERROR_INVALID_PARAMETER) {
            *alive = 0;
            return 0;
        }
        return -1;
    }
    DWORD result = WaitForSingleObject(handle, 0);
    *alive = result == WAIT_TIMEOUT ? 1 : 0;
    CloseHandle(handle);
    return 0;
}

static int terminate_raw_windows(uint32_t pid) {
    HANDLE handle = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, FALSE,
                                (DWORD)pid);
    if (handle == NULL) {
        return 0;
    }
    TerminateProcess(handle, 1);
    WaitForSingleObject(handle, 5000);
    CloseHandle(handle);
    return 0;
}
#else
static int count_open_handles(void) {
#if defined(__linux__)
    DIR *directory = opendir("/proc/self/fd");
    if (directory == NULL) {
        return -1;
    }
    int count = 0;
    struct dirent *entry;
    while ((entry = readdir(directory)) != NULL) {
        if (strcmp(entry->d_name, ".") != 0 &&
            strcmp(entry->d_name, "..") != 0) {
            count++;
        }
    }
    closedir(directory);
    return count;
#else
    long maximum = sysconf(_SC_OPEN_MAX);
    if (maximum < 0 || maximum > 65536) {
        maximum = 65536;
    }
    int count = 0;
    for (int fd = 0; fd < (int)maximum; fd++) {
        if (fcntl(fd, F_GETFD) >= 0) {
            count++;
        }
    }
    return count;
#endif
}

static int process_is_alive(uint32_t pid, int *alive) {
    if (kill((pid_t)pid, 0) == 0) {
        *alive = 1;
        return 0;
    }
    if (errno == ESRCH) {
        *alive = 0;
        return 0;
    }
    return -1;
}

static int terminate_raw_windows(uint32_t pid) {
    (void)kill((pid_t)pid, SIGKILL);
    return 0;
}
#endif

#if defined(_WIN32)
static void parent_setenv(const char *name, const char *value) {
    if (!SetEnvironmentVariableA(name, value)) {
        fprintf(stderr, "SetEnvironmentVariable failed for %s\n", name);
        failures++;
    }
}

static void parent_unsetenv(const char *name) {
    (void)SetEnvironmentVariableA(name, NULL);
}

static int parent_getenv_equals(const char *name, const char *expected) {
    char buffer[1024];
    DWORD length = GetEnvironmentVariableA(name, buffer, sizeof(buffer));
    if (length == 0 || length >= sizeof(buffer)) {
        return 0;
    }
    return strcmp(buffer, expected) == 0;
}
#else
static void parent_setenv(const char *name, const char *value) {
    if (setenv(name, value, 1) != 0) {
        fprintf(stderr, "setenv failed for %s\n", name);
        failures++;
    }
}

static void parent_unsetenv(const char *name) {
    (void)unsetenv(name);
}

static int parent_getenv_equals(const char *name, const char *expected) {
    const char *value = getenv(name);
    return value != NULL && strcmp(value, expected) == 0;
}
#endif

static int make_temp_root(void) {
#if defined(_WIN32)
    char temp[MAX_PATH];
    DWORD length = GetTempPathA(MAX_PATH, temp);
    if (length == 0 || length >= MAX_PATH) {
        return -1;
    }
    snprintf(temp_root, sizeof(temp_root), "%sseal-proc-test-%lu-%lu", temp,
             (unsigned long)GetCurrentProcessId(),
             (unsigned long)GetTickCount64());
    if (!CreateDirectoryA(temp_root, NULL)) {
        return -1;
    }
    return 0;
#else
    const char *base = getenv("TMPDIR");
    if (base == NULL || *base == '\0') {
        base = "/tmp";
    }
    snprintf(temp_root, sizeof(temp_root), "%s/seal-proc-test-XXXXXX", base);
    if (mkdtemp(temp_root) == NULL) {
        return -1;
    }
    return 0;
#endif
}

static void join_temp(char *out, size_t capacity, const char *name) {
    size_t root_length = strlen(temp_root);
    size_t name_length = strlen(name);
    if (root_length + 1 + name_length + 1 > capacity) {
        if (capacity != 0) {
            out[0] = '\0';
        }
        return;
    }
    memcpy(out, temp_root, root_length);
#if defined(_WIN32)
    out[root_length] = '\\';
#else
    out[root_length] = '/';
#endif
    memcpy(out + root_length + 1, name, name_length + 1);
}

static int make_dir_path(const char *path) {
#if defined(_WIN32)
    return CreateDirectoryA(path, NULL) ? 0 : -1;
#else
    return mkdir(path, 0700) == 0 ? 0 : -1;
#endif
}

static int chmod_path(const char *path, int mode) {
#if defined(_WIN32)
    (void)path;
    (void)mode;
    return 0;
#else
    return chmod(path, (mode_t)mode);
#endif
}

static int remove_file_path(const char *path) {
#if defined(_WIN32)
    return DeleteFileA(path) ? 0 : -1;
#else
    return unlink(path);
#endif
}

static int remove_dir_path(const char *path) {
#if defined(_WIN32)
    return RemoveDirectoryA(path) ? 0 : -1;
#else
    return rmdir(path);
#endif
}

static int write_file_path(const char *path, const void *data, size_t length) {
    FILE *file = fopen(path, "wb");
    if (file == NULL) {
        return -1;
    }
    size_t written =
        length == 0 ? 0 : fwrite(data, 1, length, file);
    int result = fclose(file);
    if (written != length || result != 0) {
        return -1;
    }
    return 0;
}

static int read_file_path(const char *path, Buffer *out) {
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        return -1;
    }
    uint8_t chunk[4096];
    for (;;) {
        size_t count = fread(chunk, 1, sizeof(chunk), file);
        if (count != 0) {
            buffer_append(out, chunk, count);
        }
        if (count < sizeof(chunk)) {
            int error = ferror(file);
            fclose(file);
            return error ? -1 : 0;
        }
    }
}

static int copy_executable(const char *destination) {
#if defined(_WIN32)
    return CopyFileA(self_path, destination, FALSE) ? 0 : -1;
#else
    if (link(self_path, destination) == 0) {
        return chmod(destination, 0755);
    }
    FILE *source = fopen(self_path, "rb");
    if (source == NULL) {
        return -1;
    }
    FILE *target = fopen(destination, "wb");
    if (target == NULL) {
        fclose(source);
        return -1;
    }
    uint8_t buffer[8192];
    int result = 0;
    for (;;) {
        size_t count = fread(buffer, 1, sizeof(buffer), source);
        if (count != 0 && fwrite(buffer, 1, count, target) != count) {
            result = -1;
            break;
        }
        if (count < sizeof(buffer)) {
            if (ferror(source)) {
                result = -1;
            }
            break;
        }
    }
    fclose(source);
    if (fclose(target) != 0) {
        result = -1;
    }
    if (result == 0) {
        result = chmod(destination, 0755);
    }
    return result;
#endif
}

static int env_block_contains(const Buffer *block, const char *entry) {
    size_t entry_length = strlen(entry);
    size_t offset = 0;
    while (offset < block->length) {
        size_t start = offset;
        while (offset < block->length && block->data[offset] != 0) {
            offset++;
        }
        size_t length = offset - start;
        if (length == entry_length &&
            memcmp(block->data + start, entry, entry_length) == 0) {
            return 1;
        }
        if (offset < block->length) {
            offset++;
        }
    }
    return 0;
}

static void cleanup_temp_root(void) {
    if (temp_root[0] == '\0') {
        return;
    }
    char path[4096];
    join_temp(path, sizeof(path), "denied");
    (void)chmod_path(path, 0700);
    const char *files[] = {
        "input.txt",
        "output.txt",
        "stderr.txt",
        "nonexec.txt",
    };
    for (size_t index = 0; index < sizeof(files) / sizeof(files[0]); index++) {
        join_temp(path, sizeof(path), files[index]);
        (void)remove_file_path(path);
    }
#if defined(_WIN32)
    const char *path_tools[] = {"path1\\seal_proc_path_tool.exe",
                                "path1\\seal_proc_shadow.exe",
                                "path2\\seal_proc_shadow.exe"};
#else
    const char *path_tools[] = {"path1/seal_proc_path_tool",
                                "path1/seal_proc_shadow",
                                "path2/seal_proc_shadow"};
#endif
    for (size_t index = 0;
         index < sizeof(path_tools) / sizeof(path_tools[0]); index++) {
        join_temp(path, sizeof(path), path_tools[index]);
        (void)remove_file_path(path);
    }
    const char *directories[] = {"cwd", "denied", "path1", "path2"};
    for (size_t index = 0;
         index < sizeof(directories) / sizeof(directories[0]); index++) {
        join_temp(path, sizeof(path), directories[index]);
        (void)remove_dir_path(path);
    }
    (void)remove_dir_path(temp_root);
    temp_root[0] = '\0';
}

/* ---------- Individual test groups ---------- */

static void expect_empty_spawned(const SealProcSpawned *spawned) {
    CHECK(spawned->process == 0);
    CHECK(spawned->control == 0);
    CHECK(spawned->pid == 0);
    CHECK(spawned->stdin_handle == SEAL_PROC_NO_HANDLE);
    CHECK(spawned->stdout_handle == SEAL_PROC_NO_HANDLE);
    CHECK(spawned->stderr_handle == SEAL_PROC_NO_HANDLE);
}

static void test_spawn_validation(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 1234;

    CHECK(seal_proc_v1_spawn(NULL, &spawned, &raw) ==
          SEAL_PROC_KIND_INVALID_INPUT);
    expect_empty_spawned(&spawned);

    const char *program = self_path;
    size_t program_length = strlen(self_path);

    /* Empty program. */
    raw = 1234;
    CHECK(spawn_core("", 0, &args, &env, NULL, 0, 0,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE, &spawned,
                     &raw) == SEAL_PROC_KIND_INVALID_INPUT);
    CHECK(raw == 0);
    expect_empty_spawned(&spawned);

    /* NUL in program. */
    const uint8_t bad_program[] = {'a', 0, 'b'};
    raw = 1234;
    CHECK(spawn_core(bad_program, sizeof(bad_program), &args, &env, NULL, 0, 0,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                     SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE, &spawned,
                     &raw) == SEAL_PROC_KIND_INVALID_INPUT);
    CHECK(raw == 0);

    /* NUL in cwd. */
    const uint8_t bad_cwd[] = {'/', 't', 0, 'x'};
    raw = 1234;
    CHECK(spawn_core(program, program_length, &args, &env, bad_cwd,
                     sizeof(bad_cwd), 1, SEAL_PROC_STDIO_INHERIT,
                     SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_INHERIT,
                     SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_INHERIT,
                     SEAL_PROC_NO_HANDLE, &spawned,
                     &raw) == SEAL_PROC_KIND_INVALID_INPUT);
    CHECK(raw == 0);

    /* Malformed argument blocks. */
    {
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.arguments = (const uint8_t *)"a";
        spec.arguments_length = 1;
        spec.argument_count = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
    }
    {
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.arguments = (const uint8_t *)"a\0extra";
        spec.arguments_length = 7;
        spec.argument_count = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
    }

    /* Malformed environment operations. */
    {
        Buffer block = {NULL, 0, 0};
        /* name contains '=' */
        buffer_append_u32_le(&block, SEAL_PROC_ENV_SET);
        buffer_append_u32_le(&block, 3);
        buffer_append_u32_le(&block, 1);
        buffer_append(&block, "A=B", 3);
        buffer_append(&block, "v", 1);
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.environment = block.data;
        spec.environment_length = block.length;
        spec.environment_count = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
        buffer_free(&block);
    }
    {
        Buffer block = {NULL, 0, 0};
        /* value contains NUL */
        buffer_append_u32_le(&block, SEAL_PROC_ENV_SET);
        buffer_append_u32_le(&block, 1);
        buffer_append_u32_le(&block, 2);
        buffer_append(&block, "A", 1);
        buffer_append(&block, "x\0", 2);
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.environment = block.data;
        spec.environment_length = block.length;
        spec.environment_count = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
        buffer_free(&block);
    }
    {
        Buffer block = {NULL, 0, 0};
        /* remove with non-empty value */
        buffer_append_u32_le(&block, SEAL_PROC_ENV_REMOVE);
        buffer_append_u32_le(&block, 1);
        buffer_append_u32_le(&block, 1);
        buffer_append(&block, "A", 1);
        buffer_append(&block, "x", 1);
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.environment = block.data;
        spec.environment_length = block.length;
        spec.environment_count = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
        buffer_free(&block);
    }
    {
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.stdin_mode = SEAL_PROC_STDIO_FILE;
        spec.stdin_file = SEAL_PROC_NO_HANDLE;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
    }
    {
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.stdin_file = 0;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
    }
    {
        SealProcSpawnSpec spec;
        spec_init(&spec);
        spec.program = (const uint8_t *)program;
        spec.program_length = program_length;
        spec.flags = 1;
        raw = 1234;
        CHECK(seal_proc_v1_spawn(&spec, &spawned, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(raw == 0);
    }
    args_free(&args);
    env_free(&env);
}

static void test_argv_round_trip(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    Buffer out = {NULL, 0, 0};
    Buffer err = {NULL, 0, 0};
    Buffer expected = {NULL, 0, 0};
    SealProcWait wait;

    args_add_str(&args, "dump-argv");
    args_add_str(&args, "");
    args_add_str(&args, "hello world");
    args_add_str(&args, "quote\"inside");
    args_add_str(&args, "back\\slash\\");
    args_add_str(&args, "tab\tvalue");
    args_add_str(&args, "caf\xc3\xa9 \xe2\x98\x83");
#if defined(_WIN32)
    /* Unpaired surrogate U+D800 in canonical WTF-8. */
    const uint8_t surrogate[] = {0xed, 0xa0, 0x80, 'x'};
    args_add(&args, surrogate, sizeof(surrogate));
#else
    const uint8_t raw_bytes[] = {0x80, 0xff, 0x01, 'z'};
    args_add(&args, raw_bytes, sizeof(raw_bytes));
#endif

    int32_t status = spawn_self_capture(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.state == SEAL_PROC_WAIT_STATE_EXITED);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        buffer_append_block_string(&expected, (const uint8_t *)self_path,
                                   strlen(self_path));
        buffer_append_block_string(&expected, (const uint8_t *)"dump-argv", 9);
        buffer_append_block_string(&expected, (const uint8_t *)"", 0);
        buffer_append_block_string(&expected, (const uint8_t *)"hello world",
                                   11);
        buffer_append_block_string(&expected, (const uint8_t *)"quote\"inside",
                                   12);
        const uint8_t backslash[] = "back\\slash\\";
        buffer_append_block_string(&expected, backslash,
                                   sizeof(backslash) - 1);
        const uint8_t tab_value[] = "tab\tvalue";
        buffer_append_block_string(&expected, tab_value,
                                   sizeof(tab_value) - 1);
        const uint8_t unicode[] = "caf\xc3\xa9 \xe2\x98\x83";
        buffer_append_block_string(&expected, unicode, sizeof(unicode) - 1);
#if defined(_WIN32)
        buffer_append_block_string(&expected, surrogate, sizeof(surrogate));
#else
        buffer_append_block_string(&expected, raw_bytes, sizeof(raw_bytes));
#endif
        expect_bytes("dump-argv output", out.data, out.length, expected.data,
                     expected.length);
        expect_bytes("dump-argv stderr", err.data, err.length, NULL, 0);
    }
    buffer_free(&out);
    buffer_free(&err);
    buffer_free(&expected);
    args_free(&args);
    env_free(&env);
}

static void test_environment(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    Buffer out = {NULL, 0, 0};
    Buffer err = {NULL, 0, 0};
    SealProcWait wait;

    parent_setenv("SEAL_PROC_PARENT", "base");
    parent_setenv("SEAL_PROC_REMOVE", "gone");
    env_reset(&env);
    env.inherit = 1;
    env_add_set_str(&env, "SEAL_PROC_A", "1");
    env_add_set_str(&env, "SEAL_PROC_B", "2");
    env_add_remove_str(&env, "SEAL_PROC_A");
    env_add_set_str(&env, "SEAL_PROC_A", "3");
    env_add_remove_str(&env, "SEAL_PROC_B");
    env_add_set_str(&env, "SEAL_PROC_EMPTY", "");
    env_add_set_str(&env, "SEAL_PROC_PARENT", "override");
    env_add_remove_str(&env, "SEAL_PROC_REMOVE");

    args_reset(&args);
    args_add_str(&args, "dump-env");
    int32_t status = spawn_self_capture(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        CHECK(env_block_contains(&out, "SEAL_PROC_PARENT=override"));
        CHECK(env_block_contains(&out, "SEAL_PROC_A=3"));
        CHECK(env_block_contains(&out, "SEAL_PROC_EMPTY="));
        CHECK(!env_block_contains(&out, "SEAL_PROC_B=2"));
        CHECK(!env_block_contains(&out, "SEAL_PROC_B=anything"));
        CHECK(!env_block_contains(&out, "SEAL_PROC_REMOVE=gone"));
        CHECK(parent_getenv_equals("SEAL_PROC_PARENT", "base"));
        CHECK(parent_getenv_equals("SEAL_PROC_REMOVE", "gone"));
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* env_clear removes inherited entries but keeps later sets. */
    env_reset(&env);
    env.inherit = 0;
    env_add_set_str(&env, "SEAL_PROC_ONLY", "present");
    args_reset(&args);
    args_add_str(&args, "dump-env");
    status = spawn_self_capture(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(env_block_contains(&out, "SEAL_PROC_ONLY=present"));
        CHECK(!env_block_contains(&out, "SEAL_PROC_PARENT=base"));
    }
    parent_unsetenv("SEAL_PROC_PARENT");
    parent_unsetenv("SEAL_PROC_REMOVE");
    buffer_free(&out);
    buffer_free(&err);
    args_free(&args);
    env_free(&env);
}

static void test_cwd_and_path(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    Buffer out = {NULL, 0, 0};
    Buffer err = {NULL, 0, 0};
    Buffer expected = {NULL, 0, 0};
    SealProcWait wait;
    char cwd_path[4096];
    char path1[4096];
    char path2[4096];
    char tool1[4096];
    char path_value[8192];

    join_temp(cwd_path, sizeof(cwd_path), "cwd");
    join_temp(path1, sizeof(path1), "path1");
    join_temp(path2, sizeof(path2), "path2");
    CHECK(make_dir_path(cwd_path) == 0);
    CHECK(make_dir_path(path1) == 0);
    CHECK(make_dir_path(path2) == 0);
#if defined(_WIN32)
    join_temp(tool1, sizeof(tool1), "path1\\seal_proc_path_tool.exe");
#else
    join_temp(tool1, sizeof(tool1), "path1/seal_proc_path_tool");
#endif
    CHECK(copy_executable(tool1) == 0);

    /* Child working directory. */
    args_reset(&args);
    args_add_str(&args, "dump-cwd");
    int32_t status = spawn_core(self_path, strlen(self_path), &args, &env,
                                cwd_path, strlen(cwd_path), 1,
                                SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        expect_bytes("dump-cwd", out.data, out.length,
                     (const uint8_t *)cwd_path, strlen(cwd_path));
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Bare program resolved from the child's modified PATH. */
    env_reset(&env);
    env.inherit = 0;
    env_add_set_str(&env, "PATH", path1);
    args_reset(&args);
    args_add_str(&args, "dump-argv");
    args_add_str(&args, "path-arg");
    status = spawn_core("seal_proc_path_tool", strlen("seal_proc_path_tool"),
                        &args, &env, NULL, 0, 0, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        buffer_clear(&expected);
        const char *bare = "seal_proc_path_tool";
        buffer_append_block_string(&expected, (const uint8_t *)bare,
                                   strlen(bare));
        buffer_append_block_string(&expected, (const uint8_t *)"dump-argv",
                                   9);
        buffer_append_block_string(&expected, (const uint8_t *)"path-arg", 8);
        expect_bytes("PATH argv[0]", out.data, out.length, expected.data,
                     expected.length);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Empty PATH entry means the child's current directory. */
    env_reset(&env);
    env.inherit = 0;
    env_add_set_str(&env, "PATH", "");
    status = spawn_core("seal_proc_path_tool",
                        strlen("seal_proc_path_tool"), &args, &env, path1,
                        strlen(path1), 1, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Permission-denied candidate falls through to the next PATH entry. */
#if !defined(_WIN32)
    char shadow1[4096];
    char shadow2[4096];
    join_temp(shadow1, sizeof(shadow1), "path1/seal_proc_shadow");
    join_temp(shadow2, sizeof(shadow2), "path2/seal_proc_shadow");
    CHECK(write_file_path(shadow1, "not executable", 14) == 0);
    CHECK(chmod_path(shadow1, 0644) == 0);
    CHECK(copy_executable(shadow2) == 0);
    snprintf(path_value, sizeof(path_value), "%s:%s", path1, path2);
    env_reset(&env);
    env.inherit = 0;
    env_add_set_str(&env, "PATH", path_value);
    status = spawn_core("seal_proc_shadow", strlen("seal_proc_shadow"), &args,
                        &env, NULL, 0, 0, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                        SEAL_PROC_NO_HANDLE, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);
    /* Only the denied candidate remains: permission denied. */
    env_reset(&env);
    env.inherit = 0;
    env_add_set_str(&env, "PATH", path1);
    status = spawn_core("seal_proc_shadow", strlen("seal_proc_shadow"), &args,
                        &env, NULL, 0, 0, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_INHERIT,
                        SEAL_PROC_NO_HANDLE, &spawned, &raw);
    CHECK(status == SEAL_PROC_KIND_PERMISSION_DENIED);
    CHECK(raw == EACCES);
    expect_empty_spawned(&spawned);
#endif

    buffer_free(&out);
    buffer_free(&err);
    buffer_free(&expected);
    args_free(&args);
    env_free(&env);
}

static void test_stdio_and_capture(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    Buffer out = {NULL, 0, 0};
    Buffer err = {NULL, 0, 0};
    Buffer expected_out = {NULL, 0, 0};
    Buffer expected_err = {NULL, 0, 0};
    SealProcWait wait;

    /* Pipe stdin data, EOF, stdout/stderr pipes, and readiness. */
    args_reset(&args);
    args_add_str(&args, "echo-stdin");
    int32_t status = spawn_core(self_path, strlen(self_path), &args, &env, NULL,
                                0, 0, SEAL_PROC_STDIO_PIPE,
                                SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                                SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
                                SEAL_PROC_NO_HANDLE, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(spawned.stdin_handle != SEAL_PROC_NO_HANDLE);
        CHECK(spawned.stdout_handle != SEAL_PROC_NO_HANDLE);
        CHECK(spawned.stderr_handle != SEAL_PROC_NO_HANDLE);
        uint32_t events = 0;
        int32_t ready_raw = 0;
        int32_t ready_status = seal_proc_v1_ready(
            spawned.process, spawned.stdin_handle, spawned.stdout_handle,
            spawned.stderr_handle, 1, 0, 0, &events, &ready_raw);
#if defined(_WIN32)
        /* Windows has no writable-ready event for stdin. */
        CHECK(ready_status == 1);
        CHECK(events == 0);
#else
        CHECK(ready_status == 0);
        CHECK((events & SEAL_PROC_EVENT_STDIN_WRITABLE) != 0);
        CHECK((events & SEAL_PROC_EVENT_EXITED) == 0);
        CHECK((events & SEAL_PROC_EVENT_STDOUT_READABLE) == 0);
        CHECK((events & SEAL_PROC_EVENT_STDERR_READABLE) == 0);
#endif
        const uint8_t input[] = "stdin-data\nsecond line";
        CHECK(write_pipe_all(spawned.stdin_handle, input,
                             sizeof(input) - 1) == 0);
        close_pipe_checked(&spawned.stdin_handle);
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        expect_bytes("echo-stdin output", out.data, out.length, input,
                     sizeof(input) - 1);
        expect_bytes("echo-stdin stderr", err.data, err.length, NULL, 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Large concurrent stdout and stderr transfer, larger than a pipe buffer. */
    args_reset(&args);
    args_add_str(&args, "write-large");
    args_add_str(&args, "128");
    args_add_str(&args, "128");
    args_add_str(&args, "4096");
    status = spawn_core(self_path, strlen(self_path), &args, &env, NULL, 0, 0,
                        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, &spawned,
                        &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(spawned.stdout_handle != SEAL_PROC_NO_HANDLE);
        CHECK(spawned.stderr_handle != SEAL_PROC_NO_HANDLE);
        CHECK(drain_child_capture(&spawned, &out, &err, 15, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        fill_expected_chunks(&expected_out, 128, 4096, 37u);
        fill_expected_chunks(&expected_err, 128, 4096, 74u);
        expect_bytes("large stdout", out.data, out.length, expected_out.data,
                     expected_out.length);
        expect_bytes("large stderr", err.data, err.length, expected_err.data,
                     expected_err.length);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Output stream separation and readiness bits one stream at a time. */
    args_reset(&args);
    args_reset(&args);
    args_add_str(&args, "write-large");
    args_add_str(&args, "1");
    args_add_str(&args, "0");
    args_add_str(&args, "4096");
    args_add_str(&args, "200");
    status = spawn_core(self_path, strlen(self_path), &args, &env, NULL, 0, 0,
                        SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, &spawned,
                        &raw);
    CHECK(status == 0);
    if (status == 0) {
        uint32_t events = 0;
        int32_t ready_raw = 0;
        int32_t ready_status = seal_proc_v1_ready(
            spawned.process, SEAL_PROC_NO_HANDLE, spawned.stdout_handle,
            spawned.stderr_handle, 0, 10, 0, &events, &ready_raw);
        CHECK(ready_status == 0);
        CHECK((events & SEAL_PROC_EVENT_STDOUT_READABLE) != 0);
        CHECK((events & SEAL_PROC_EVENT_STDERR_READABLE) == 0);
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        fill_expected_chunks(&expected_out, 1, 4096, 37u);
        expect_bytes("stdout-only output", out.data, out.length,
                     expected_out.data, expected_out.length);
        expect_bytes("stdout-only stderr", err.data, err.length, NULL, 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    args_reset(&args);
    args_add_str(&args, "write-large");
    args_add_str(&args, "0");
    args_add_str(&args, "1");
    args_add_str(&args, "4096");
    args_add_str(&args, "200");
    status = spawn_core(self_path, strlen(self_path), &args, &env, NULL, 0, 0,
                        SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, &spawned,
                        &raw);
    CHECK(status == 0);
    if (status == 0) {
        uint32_t events = 0;
        int32_t ready_raw = 0;
        int32_t ready_status = seal_proc_v1_ready(
            spawned.process, SEAL_PROC_NO_HANDLE, spawned.stdout_handle,
            spawned.stderr_handle, 0, 10, 0, &events, &ready_raw);
        CHECK(ready_status == 0);
        CHECK((events & SEAL_PROC_EVENT_STDERR_READABLE) != 0);
        CHECK((events & SEAL_PROC_EVENT_STDOUT_READABLE) == 0);
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        fill_expected_chunks(&expected_err, 1, 4096, 74u);
        expect_bytes("stderr-only stdout", out.data, out.length, NULL, 0);
        expect_bytes("stderr-only stderr", err.data, err.length,
                     expected_err.data, expected_err.length);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Null stdin produces immediate EOF; null stdout discards output. */
    args_reset(&args);
    args_add_str(&args, "echo-stdin");
    status = spawn_core(self_path, strlen(self_path), &args, &env, NULL, 0, 0,
                        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, &spawned,
                        &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        expect_bytes("null stdin stdout", out.data, out.length, NULL, 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);
    args_reset(&args);
    args_add_str(&args, "write-large");
    args_add_str(&args, "1");
    args_add_str(&args, "0");
    args_add_str(&args, "4096");
    status = spawn_core(self_path, strlen(self_path), &args, &env, NULL, 0, 0,
                        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, &spawned,
                        &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(spawned.stdout_handle == SEAL_PROC_NO_HANDLE);
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        expect_bytes("null stdout output", out.data, out.length, NULL, 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);
    buffer_free(&out);
    buffer_free(&err);
    buffer_free(&expected_out);
    buffer_free(&expected_err);
    args_free(&args);
    env_free(&env);
}

static void test_file_stdio(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    SealProcWait wait;
    char input_name[4096];
    char output_name[4096];
    char error_name[4096];
    join_temp(input_name, sizeof(input_name), "input.txt");
    join_temp(output_name, sizeof(output_name), "output.txt");
    join_temp(error_name, sizeof(error_name), "stderr.txt");
    const uint8_t input[] = "file input bytes\n";
    CHECK(write_file_path(input_name, input, sizeof(input) - 1) == 0);

    int32_t open_raw = 0;
    uint64_t input_handle = 0;
    CHECK(seal_fs_v1_open((const uint8_t *)input_name, strlen(input_name),
                          SEAL_FS_OPEN_READ, &input_handle,
                          &open_raw) == 0);
    uint64_t output_handle = 0;
    CHECK(seal_fs_v1_open(
              (const uint8_t *)output_name, strlen(output_name),
              SEAL_FS_OPEN_WRITE | SEAL_FS_OPEN_CREATE |
                  SEAL_FS_OPEN_TRUNCATE,
              &output_handle, &open_raw) == 0);
    uint64_t error_handle = 0;
    CHECK(seal_fs_v1_open(
              (const uint8_t *)error_name, strlen(error_name),
              SEAL_FS_OPEN_WRITE | SEAL_FS_OPEN_CREATE |
                  SEAL_FS_OPEN_TRUNCATE,
              &error_handle, &open_raw) == 0);

    args_reset(&args);
    args_add_str(&args, "echo-stdin");
    int32_t status = spawn_core(
        self_path, strlen(self_path), &args, &env, NULL, 0, 0,
        SEAL_PROC_STDIO_FILE, input_handle, SEAL_PROC_STDIO_FILE,
        output_handle, SEAL_PROC_STDIO_FILE, error_handle, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
    }
    /* The caller still owns and can close the original file handles. */
    CHECK(seal_fs_v1_close_file(input_handle, &open_raw) == 0);
    CHECK(seal_fs_v1_close_file(output_handle, &open_raw) == 0);
    CHECK(seal_fs_v1_close_file(error_handle, &open_raw) == 0);

    Buffer output = {NULL, 0, 0};
    Buffer error = {NULL, 0, 0};
    CHECK(read_file_path(output_name, &output) == 0);
    CHECK(read_file_path(error_name, &error) == 0);
    expect_bytes("redirected stdout", output.data, output.length, input,
                 sizeof(input) - 1);
    expect_bytes("redirected stderr", error.data, error.length, NULL, 0);
    buffer_free(&output);
    buffer_free(&error);
    args_free(&args);
    env_free(&env);
}

static void test_exit_and_waits(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    SealProcWait wait;

#if defined(_WIN32)
    const unsigned long codes[] = {0, 1, 42, 255, 0x12345678UL};
#else
    const unsigned long codes[] = {0, 1, 42, 255};
#endif
    for (size_t index = 0; index < sizeof(codes) / sizeof(codes[0]); index++) {
        args_reset(&args);
        args_add_str(&args, "exit-code");
        char text[64];
        int length = snprintf(text, sizeof(text), "%lu", codes[index]);
        args_add(&args, text, (size_t)length);
        int32_t status =
            spawn_self_mode_args(&args, &env, &spawned, &raw);
        CHECK(status == 0);
        if (status == 0) {
            CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
            CHECK(wait.state == SEAL_PROC_WAIT_STATE_EXITED);
            CHECK(wait.has_exit_code == 1);
            CHECK(wait.has_signal == 0);
#if defined(_WIN32)
            CHECK(wait.exit_code == (uint32_t)codes[index]);
#else
            CHECK(wait.exit_code == (uint32_t)(codes[index] & 0xffUL));
#endif
        }
    }

    /* wait_timeout: zero timeout, nonzero timeout, then kill and reap. */
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    int32_t status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        memset(&wait, 0xff, sizeof(wait));
        raw = 1234;
        CHECK(seal_proc_v1_wait(spawned.process, 0, 0, &wait, &raw) == 1);
        CHECK(raw == 0);
        CHECK(wait.state == 0 && wait.has_exit_code == 0 &&
              wait.has_signal == 0 && wait.exit_code == 0 &&
              wait.signal == 0 && wait.core_dumped == 0);
        raw = 1234;
        CHECK(seal_proc_v1_wait(spawned.process, 0, 50000000, &wait, &raw) ==
              1);
        CHECK(raw == 0);
        CHECK(wait.state == 0);
        uint32_t events = 0;
        raw = 1234;
        CHECK(seal_proc_v1_ready(spawned.process, SEAL_PROC_NO_HANDLE,
                                 SEAL_PROC_NO_HANDLE, SEAL_PROC_NO_HANDLE, 0,
                                 0, 0, &events, &raw) == 1);
        CHECK(events == 0);
        CHECK(raw == 0);
        CHECK(seal_proc_v1_kill(spawned.process, spawned.process, 0, &raw) ==
              0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
        CHECK(wait.state == SEAL_PROC_WAIT_STATE_EXITED);
#if defined(_WIN32)
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 1);
#else
        CHECK(wait.has_signal == 1 && wait.signal == (uint32_t)SIGKILL);
#endif
    }

    /* terminate targets the direct child. */
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(seal_proc_v1_terminate(spawned.process, spawned.process, 0,
                                     &raw) == 0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
#if defined(_WIN32)
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 1);
#else
        CHECK(wait.has_signal == 1 && wait.signal == (uint32_t)SIGTERM);
#endif
    }

#if !defined(_WIN32)
    /* send_signal and core-dumped reporting. */
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(seal_proc_v1_send_signal(spawned.process, 0, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(seal_proc_v1_send_signal(spawned.process, SIGTERM, &raw) == 0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
        CHECK(wait.has_signal == 1 && wait.signal == (uint32_t)SIGTERM);
        CHECK(wait.core_dumped == 0);
    }
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(seal_proc_v1_send_signal(spawned.process, SIGABRT, &raw) == 0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
        CHECK(wait.has_signal == 1 && wait.signal == (uint32_t)SIGABRT);
        struct rlimit core_limit;
        int core_enabled =
            getrlimit(RLIMIT_CORE, &core_limit) == 0 &&
            core_limit.rlim_cur != 0;
        CHECK(wait.core_dumped == (core_enabled ? 1 : 0));
    }
#else
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        raw = 1234;
        CHECK(seal_proc_v1_send_signal(spawned.process, 1, &raw) ==
              SEAL_PROC_KIND_UNSUPPORTED);
        CHECK(raw == ERROR_CALL_NOT_IMPLEMENTED);
        CHECK(seal_proc_v1_kill(spawned.process, spawned.process, 0, &raw) ==
              0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
    }
#endif
    args_free(&args);
    env_free(&env);
}

#if defined(_WIN32)
static int spawn_grandchild_pid_discovery(SealProcSpawned *spawned,
                                          uint32_t *grandchild_pid) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    args_add_str(&args, "grandchild");
    int32_t raw = 0;
    int32_t status = spawn_core(self_path, strlen(self_path), &args, &env, NULL,
                                0, 0, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                                spawned, &raw);
    args_free(&args);
    env_free(&env);
    if (status != 0) {
        return -1;
    }
    char line[128];
    if (read_line_pipe(spawned, line, sizeof(line)) != 0) {
        return -1;
    }
    char *end = NULL;
    unsigned long value = strtoul(line, &end, 10);
    if (end == line || value == 0) {
        return -1;
    }
    *grandchild_pid = (uint32_t)value;
    return 0;
}
#else
static int spawn_grandchild_pid_discovery(SealProcSpawned *spawned,
                                          uint32_t *grandchild_pid) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    args_add_str(&args, "grandchild");
    int32_t raw = 0;
    int32_t status = spawn_core(self_path, strlen(self_path), &args, &env, NULL,
                                0, 0, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
                                spawned, &raw);
    args_free(&args);
    env_free(&env);
    if (status != 0) {
        return -1;
    }
    char line[128];
    if (read_line_pipe(spawned, line, sizeof(line)) != 0) {
        return -1;
    }
    char *end = NULL;
    unsigned long value = strtoul(line, &end, 10);
    if (end == line || value == 0) {
        return -1;
    }
    *grandchild_pid = (uint32_t)value;
    return 0;
}
#endif

static void test_process_tree(void) {
    for (int action = 0; action < 2; action++) {
        SealProcSpawned spawned;
        int32_t raw = 0;
        SealProcWait wait;
        uint32_t grandchild_pid = 0;
        CHECK(spawn_grandchild_pid_discovery(&spawned, &grandchild_pid) == 0);
        if (grandchild_pid == 0) {
            return;
        }
        uint64_t tree_group = spawned.process;
#if defined(_WIN32)
        tree_group = spawned.control;
#endif
        int32_t status = action == 0
                             ? seal_proc_v1_kill(spawned.process, tree_group, 1,
                                                 &raw)
                             : seal_proc_v1_terminate(spawned.process,
                                                      tree_group, 1, &raw);
        CHECK(status == 0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
#if defined(_WIN32)
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 1);
#else
        uint32_t expected_signal = action == 0 ? (uint32_t)SIGKILL
                                               : (uint32_t)SIGTERM;
        CHECK(wait.has_signal == 1 && wait.signal == expected_signal);
#endif
        int gone = 0;
        for (int attempt = 0; attempt < 400; attempt++) {
            int alive = 1;
            if (process_is_alive(grandchild_pid, &alive) == 0 && !alive) {
                gone = 1;
                break;
            }
#if defined(_WIN32)
            Sleep(5);
#else
            struct timespec pause = {0, 5000000};
            nanosleep(&pause, NULL);
#endif
        }
        if (!gone) {
            fprintf(stderr, "grandchild %u survived process-tree signal\n",
                    grandchild_pid);
            failures++;
            (void)terminate_raw_windows(grandchild_pid);
        }
    }
}

static void test_detach(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    SealProcWait wait;
    args_add_str(&args, "sleep");
    args_add_str(&args, "3000");
    int32_t status = spawn_self_mode_args(&args, &env, &spawned, &raw);
    CHECK(status == 0);
    if (status != 0) {
        args_free(&args);
        env_free(&env);
        return;
    }
#if defined(_WIN32)
    CHECK(seal_proc_v1_detach(spawned.process, spawned.control, &raw) == 0);
    int alive = 0;
    CHECK(process_is_alive(spawned.pid, &alive) == 0);
    CHECK(alive == 1);
    CHECK(seal_proc_v1_release(spawned.process, spawned.control, 0, &raw) == 0);
    CHECK(process_is_alive(spawned.pid, &alive) == 0);
    CHECK(alive == 1);
    (void)terminate_raw_windows(spawned.pid);
    spawned.process = 0;
    spawned.control = 0;
#else
    CHECK(seal_proc_v1_detach(spawned.process, spawned.control, &raw) == 0);
    CHECK(seal_proc_v1_release(spawned.process, spawned.control, 1, &raw) == 0);
    int alive = 0;
    CHECK(process_is_alive(spawned.process, &alive) == 0);
    CHECK(alive == 1);
    CHECK(seal_proc_v1_kill(spawned.process, spawned.process, 0, &raw) == 0);
    CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
#endif
    args_free(&args);
    env_free(&env);
}

static void test_spawn_failures(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;

    const char *missing = "seal-proc-program-that-does-not-exist";
    args_reset(&args);
    args_add_str(&args, "dump-argv");
    int32_t status = spawn_core(missing, strlen(missing), &args, &env, NULL, 0,
                                0, SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                                &spawned, &raw);
    CHECK(status == SEAL_PROC_KIND_NOT_FOUND);
    expect_empty_spawned(&spawned);
    CHECK(raw != 0);
#if !defined(_WIN32)
    CHECK(raw == ENOENT);
    int child_status = 0;
    CHECK(waitpid(-1, &child_status, WNOHANG) == -1 && errno == ECHILD);
#endif

    char denied_path[4096];
    join_temp(denied_path, sizeof(denied_path), "denied");
    CHECK(make_dir_path(denied_path) == 0);
    args_reset(&args);
    args_add_str(&args, "dump-cwd");
#if !defined(_WIN32)
    if (geteuid() != 0) {
        CHECK(chmod_path(denied_path, 0000) == 0);
        raw = 0;
        status = spawn_core(self_path, strlen(self_path), &args, &env,
                            denied_path, strlen(denied_path), 1,
                            SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                            SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                            SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
                            &spawned, &raw);
        CHECK(status == SEAL_PROC_KIND_PERMISSION_DENIED);
        CHECK(raw == EACCES);
        expect_empty_spawned(&spawned);
        CHECK(waitpid(-1, &child_status, WNOHANG) == -1 && errno == ECHILD);
        CHECK(chmod_path(denied_path, 0700) == 0);
    }
#else
    (void)status;
    (void)denied_path;
#endif

#if !defined(_WIN32)
    char nonexec_path[4096];
    join_temp(nonexec_path, sizeof(nonexec_path), "nonexec.txt");
    CHECK(write_file_path(nonexec_path, "#!/bin/sh\nexit 0\n", 15) == 0);
    CHECK(chmod_path(nonexec_path, 0644) == 0);
    raw = 0;
    status = spawn_core(nonexec_path, strlen(nonexec_path), &args, &env, NULL,
                        0, 0, SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                        SEAL_PROC_STDIO_INHERIT, SEAL_PROC_NO_HANDLE,
                        &spawned, &raw);
    CHECK(status == SEAL_PROC_KIND_PERMISSION_DENIED);
    CHECK(raw == EACCES);
    expect_empty_spawned(&spawned);
    CHECK(waitpid(-1, &child_status, WNOHANG) == -1 && errno == ECHILD);
#endif

    (void)status;
    args_free(&args);
    env_free(&env);
}

static void test_cleanup_loop(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    SealProcWait wait;
    args_reset(&args);
    args_add_str(&args, "exit-code");
    args_add_str(&args, "0");

    int before = count_open_handles();
    CHECK(before >= 0);
    for (int iteration = 0; iteration < 64; iteration++) {
        raw = 0;
        int32_t status = spawn_core(
            self_path, strlen(self_path), &args, &env, NULL, 0, 0,
            SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
            SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
            &spawned, &raw);
        CHECK(status == 0);
        if (status != 0) {
            continue;
        }
        close_pipe_checked(&spawned.stdin_handle);
        close_pipe_checked(&spawned.stdout_handle);
        close_pipe_checked(&spawned.stderr_handle);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
    }
    /* Failure paths also leave no descriptor or child behind. */
    const char *missing = "seal-proc-program-that-does-not-exist";
    for (int iteration = 0; iteration < 16; iteration++) {
        int32_t status = spawn_core(
            missing, strlen(missing), &args, &env, NULL, 0, 0,
            SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
            SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
            &spawned, &raw);
        CHECK(status == SEAL_PROC_KIND_NOT_FOUND);
        expect_empty_spawned(&spawned);
    }
    int after = count_open_handles();
    CHECK(after == before);
#if !defined(_WIN32)
    int child_status = 0;
    CHECK(waitpid(-1, &child_status, WNOHANG) == -1 && errno == ECHILD);
#endif
    args_free(&args);
    env_free(&env);
}

static void abort_spawned_capture(SealProcSpawned *spawned,
                                  SealProcWait *wait) {
    int32_t raw = 0;
    if (spawned->stdin_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&spawned->stdin_handle);
    }
    if (spawned->stdout_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&spawned->stdout_handle);
    }
    if (spawned->stderr_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&spawned->stderr_handle);
    }
    if (spawned->process != 0) {
        uint64_t group =
            spawned->control != 0 ? spawned->control : spawned->process;
        (void)seal_proc_v1_kill(spawned->process, group, 1, &raw);
        if (wait != NULL) {
            int32_t wait_raw = 0;
            (void)seal_proc_v1_wait(spawned->process, -1, 0, wait, &wait_raw);
        }
        int32_t release_raw = 0;
        (void)seal_proc_v1_release(spawned->process, spawned->control, 0,
                                   &release_raw);
        spawned->process = 0;
        spawned->control = 0;
    }
}

static int multiplex_echo_large(SealProcSpawned *spawned,
                                const uint8_t *input, size_t length,
                                Buffer *out, Buffer *err,
                                int64_t timeout_seconds, SealProcWait *wait,
                                int32_t *raw_error) {
    uint64_t pump = 0;
    int use_pump = 0;
    int feeding = spawned->stdin_handle != SEAL_PROC_NO_HANDLE;
    size_t offset = 0;
#if defined(_WIN32)
    if (feeding) {
        int32_t start_raw = 0;
        int32_t start_status = seal_proc_v1_input_start(
            spawned->stdin_handle, input, length, &pump, &start_raw);
        if (start_status != 0) {
            fprintf(stderr, "input pump start failed: %d raw %d\n",
                    start_status, start_raw);
            failures++;
            abort_spawned_capture(spawned, wait);
            return -1;
        }
        use_pump = 1;
        feeding = 0;
    }
#endif
    int result = 0;
    int exited = 0;
    while (!exited && result == 0) {
        uint32_t events = 0;
        int32_t ready_raw = 0;
        int want_write = (!use_pump && feeding) ? 1 : 0;
        int32_t wait_seconds = (int32_t)timeout_seconds;
        int32_t wait_nanos = 0;
        if (use_pump) {
            wait_seconds = 0;
            wait_nanos = 20000000;
        }
        int32_t ready_status = seal_proc_v1_ready(
            spawned->process,
            want_write ? spawned->stdin_handle : SEAL_PROC_NO_HANDLE,
            spawned->stdout_handle, spawned->stderr_handle,
            (uint32_t)want_write, wait_seconds, wait_nanos, &events,
            &ready_raw);
        if (ready_status == 1) {
            if (!use_pump) {
                fprintf(stderr, "large capture timed out\n");
                failures++;
                result = 1;
                break;
            }
        } else if (ready_status != 0) {
            fprintf(stderr, "large capture ready failed: %d raw %d\n",
                    ready_status, ready_raw);
            failures++;
            result = 1;
            break;
        }
        if ((events & SEAL_PROC_EVENT_EXITED) != 0) {
            exited = 1;
        }
        if ((events & SEAL_PROC_EVENT_STDOUT_READABLE) != 0 &&
            spawned->stdout_handle != SEAL_PROC_NO_HANDLE) {
            uint8_t chunk[65536];
            size_t chunk_length = 0;
            if (read_some_ready(spawned->stdout_handle, chunk,
                                sizeof(chunk), &chunk_length) != 0) {
                failures++;
                result = 1;
                break;
            }
            if (chunk_length == 0) {
                close_pipe_checked(&spawned->stdout_handle);
            } else {
                buffer_append(out, chunk, chunk_length);
            }
        }
        if ((events & SEAL_PROC_EVENT_STDERR_READABLE) != 0 &&
            spawned->stderr_handle != SEAL_PROC_NO_HANDLE) {
            uint8_t chunk[65536];
            size_t chunk_length = 0;
            if (read_some_ready(spawned->stderr_handle, chunk,
                                sizeof(chunk), &chunk_length) != 0) {
                failures++;
                result = 1;
                break;
            }
            if (chunk_length == 0) {
                close_pipe_checked(&spawned->stderr_handle);
            } else {
                buffer_append(err, chunk, chunk_length);
            }
        }
        if (want_write && (events & SEAL_PROC_EVENT_STDIN_WRITABLE) != 0 &&
            feeding) {
            size_t remaining = length - offset;
            size_t want = remaining > 4096 ? 4096 : remaining;
            if (want == 0) {
                close_pipe_checked(&spawned->stdin_handle);
                feeding = 0;
            } else {
                size_t written = 0;
                int32_t write_raw = 0;
                int32_t write_status = seal_fs_v1_write(
                    spawned->stdin_handle, input + offset, want, &written,
                    &write_raw);
                if (write_status == SEAL_PROC_KIND_INTERRUPTED) {
                    /* Retry on the next writable observation. */
                } else if (write_status == SEAL_PROC_KIND_UNEXPECTED_EOF) {
                    close_pipe_checked(&spawned->stdin_handle);
                    feeding = 0;
                } else if (write_status != 0 || written == 0) {
                    fprintf(stderr,
                            "large capture stdin write failed: %d raw %d\n",
                            write_status, write_raw);
                    failures++;
                    result = 1;
                    break;
                } else {
                    offset += written;
                    if (offset >= length) {
                        close_pipe_checked(&spawned->stdin_handle);
                        feeding = 0;
                    }
                }
            }
        }
#if defined(_WIN32)
        if (use_pump) {
            int32_t state = 0;
            size_t pump_written = 0;
            int32_t poll_raw = 0;
            int32_t poll_status =
                seal_proc_v1_input_poll(pump, &state, &pump_written, &poll_raw);
            if (poll_status != 0) {
                fprintf(stderr, "input pump poll failed: %d raw %d\n",
                        poll_status, poll_raw);
                failures++;
                result = 1;
                break;
            }
            if (state != SEAL_PROC_INPUT_STATE_RUNNING) {
                int32_t finish_state = 0;
                size_t finish_written = 0;
                int32_t finish_raw = 0;
                int32_t finish_status = seal_proc_v1_input_finish(
                    pump, 0, &finish_state, &finish_written, &finish_raw);
                pump = 0;
                use_pump = 0;
                close_pipe_checked(&spawned->stdin_handle);
                if (finish_status != 0) {
                    fprintf(stderr,
                            "input pump finish failed: %d raw %d\n",
                            finish_status, finish_raw);
                    failures++;
                    result = 1;
                    break;
                }
            }
        }
#endif
        if (exited) {
            break;
        }
    }
    if (use_pump) {
        int32_t finish_state = 0;
        size_t finish_written = 0;
        int32_t finish_raw = 0;
        int32_t finish_status = seal_proc_v1_input_finish(
            pump, 1, &finish_state, &finish_written, &finish_raw);
        pump = 0;
        use_pump = 0;
        if (finish_status != 0 && result == 0) {
            fprintf(stderr, "input pump cancel failed: %d raw %d\n",
                    finish_status, finish_raw);
            failures++;
            result = 1;
        }
        if (spawned->stdin_handle != SEAL_PROC_NO_HANDLE) {
            close_pipe_checked(&spawned->stdin_handle);
        }
    }
    if (result != 0) {
        abort_spawned_capture(spawned, wait);
        return -1;
    }
    if (spawned->stdin_handle != SEAL_PROC_NO_HANDLE) {
        close_pipe_checked(&spawned->stdin_handle);
    }
    return drain_child_capture(spawned, out, err, timeout_seconds, wait,
                               raw_error);
}

static void test_capture_extended(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    SealProcSpawned spawned;
    int32_t raw = 0;
    SealProcWait wait;
    Buffer out = {NULL, 0, 0};
    Buffer err = {NULL, 0, 0};

    /* A descendant keeps the pipes open after the direct child exits. */
    args_reset(&args);
    args_add_str(&args, "spawn-descendant-exit");
    int32_t status = spawn_core(
        self_path, strlen(self_path), &args, &env, NULL, 0, 0,
        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
        &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        CHECK(drain_child_capture(&spawned, &out, &err, 10, &wait, &raw) == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        expect_bytes("descendant stdout", out.data, out.length,
                     (const uint8_t *)"parent", 6);
        expect_bytes("descendant stderr", err.data, err.length, NULL, 0);
    }
    buffer_clear(&out);
    buffer_clear(&err);

    /* Pipe-only readiness with process 0 after consuming the wait status. */
    args_reset(&args);
    args_add_str(&args, "exit-code");
    args_add_str(&args, "0");
    status = spawn_core(
        self_path, strlen(self_path), &args, &env, NULL, 0, 0,
        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
        &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        int32_t wait_raw = 0;
        CHECK(seal_proc_v1_wait(spawned.process, -1, 0, &wait, &wait_raw) ==
              0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        uint64_t stdout_handle = spawned.stdout_handle;
        spawned.stdout_handle = SEAL_PROC_NO_HANDLE;
        int finished = 0;
        int saw_exited = 0;
        for (int attempt = 0; attempt < 8 && !finished; attempt++) {
            uint32_t events = 0;
            int32_t ready_raw = 0;
            int32_t ready_status = seal_proc_v1_ready(
                0, SEAL_PROC_NO_HANDLE, stdout_handle, SEAL_PROC_NO_HANDLE, 0,
                0, 0, &events, &ready_raw);
            CHECK(ready_status == 0 || ready_status == 1);
            if (ready_status != 0) {
                finished = 1;
                break;
            }
            if ((events & SEAL_PROC_EVENT_EXITED) != 0) {
                saw_exited = 1;
            }
            if ((events & SEAL_PROC_EVENT_STDOUT_READABLE) != 0 &&
                stdout_handle != SEAL_PROC_NO_HANDLE) {
                uint8_t chunk[64];
                size_t chunk_length = 0;
                if (read_some_ready(stdout_handle, chunk, sizeof(chunk),
                                    &chunk_length) != 0) {
                    failures++;
                    break;
                }
                if (chunk_length == 0) {
                    close_pipe_checked(&stdout_handle);
                }
            }
        }
        CHECK(!saw_exited);
        if (stdout_handle != SEAL_PROC_NO_HANDLE) {
            close_pipe_checked(&stdout_handle);
        }
        int32_t release_raw = 0;
        CHECK(seal_proc_v1_release(spawned.process, spawned.control, 0,
                                   &release_raw) == 0);
        spawned.process = 0;
        spawned.control = 0;
    }

    /* A broken stdin pipe reports UNEXPECTED_EOF and never kills the parent. */
    args_reset(&args);
    args_add_str(&args, "exit-code");
    args_add_str(&args, "0");
    status = spawn_core(
        self_path, strlen(self_path), &args, &env, NULL, 0, 0,
        SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL,
        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
        &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        int32_t wait_raw = 0;
        CHECK(seal_proc_v1_wait(spawned.process, -1, 0, &wait, &wait_raw) ==
              0);
        uint8_t byte = 'x';
        size_t written = 0;
        int32_t write_raw = 0;
        int32_t write_status = seal_fs_v1_write(
            spawned.stdin_handle, &byte, 1, &written, &write_raw);
        CHECK(write_status == SEAL_PROC_KIND_UNEXPECTED_EOF);
        CHECK(write_raw != 0);
        close_pipe_checked(&spawned.stdin_handle);
        int32_t release_raw = 0;
        CHECK(seal_proc_v1_release(spawned.process, spawned.control, 0,
                                   &release_raw) == 0);
        spawned.process = 0;
        spawned.control = 0;
    }

    /* Input pump argument validation and POSIX unsupported mapping. */
    {
        uint64_t pump = 99;
        int32_t start_raw = 1234;
        uint8_t byte = 'x';
        CHECK(seal_proc_v1_input_start(0, &byte, 1, &pump, &start_raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(pump == 0);
        CHECK(seal_proc_v1_input_start(12, NULL, 1, &pump, &start_raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(seal_proc_v1_input_start(12, &byte, 0, &pump, &start_raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        int32_t state = -1;
        size_t written = 0;
        CHECK(seal_proc_v1_input_poll(0, &state, &written, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(seal_proc_v1_input_poll(1, NULL, &written, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(seal_proc_v1_input_finish(1, 2, &state, &written, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
        CHECK(seal_proc_v1_input_finish(0, 0, &state, &written, &raw) ==
              SEAL_PROC_KIND_INVALID_INPUT);
#if !defined(_WIN32)
        pump = 77;
        CHECK(seal_proc_v1_input_start(1, &byte, 1, &pump, &start_raw) ==
              SEAL_PROC_KIND_UNSUPPORTED);
        CHECK(pump == 0);
        CHECK(seal_proc_v1_input_poll(1, &state, &written, &raw) ==
              SEAL_PROC_KIND_UNSUPPORTED);
        CHECK(seal_proc_v1_input_finish(1, 0, &state, &written, &raw) ==
              SEAL_PROC_KIND_UNSUPPORTED);
#endif
    }

    /* Large input and echoed output larger than the pipe capacity. */
    const size_t large_size = 262144;
    uint8_t *large = (uint8_t *)xmalloc(large_size);
    for (size_t index = 0; index < large_size; index++) {
        large[index] = (uint8_t)((index * 31u + 7u) & 0xffu);
    }
    int before = count_open_handles();
    CHECK(before >= 0);
    for (int iteration = 0; iteration < 4; iteration++) {
        args_reset(&args);
        args_add_str(&args, "echo-stdin");
        raw = 0;
        status = spawn_core(
            self_path, strlen(self_path), &args, &env, NULL, 0, 0,
            SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
            SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE, SEAL_PROC_NO_HANDLE,
            &spawned, &raw);
        CHECK(status == 0);
        if (status != 0) {
            break;
        }
        buffer_clear(&out);
        buffer_clear(&err);
        if (multiplex_echo_large(&spawned, large, large_size, &out, &err,
                                 15, &wait, &raw) != 0) {
            failures++;
            break;
        }
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        expect_bytes("large echo stdout", out.data, out.length, large,
                     large_size);
        expect_bytes("large echo stderr", err.data, err.length, NULL, 0);
    }
    int after = count_open_handles();
    if (before >= 0 && after >= 0) {
        CHECK(after == before);
    }
    free(large);
    buffer_clear(&out);
    buffer_clear(&err);

    /* Ready timeout returns 1, and the tree can be killed and reaped. */
    args_reset(&args);
    args_add_str(&args, "sleep");
    args_add_str(&args, "5000");
    status = spawn_core(
        self_path, strlen(self_path), &args, &env, NULL, 0, 0,
        SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_PIPE,
        SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
        &spawned, &raw);
    CHECK(status == 0);
    if (status == 0) {
        uint32_t events = 99;
        int32_t ready_raw = 0;
        int32_t ready_status = seal_proc_v1_ready(
            spawned.process, SEAL_PROC_NO_HANDLE, spawned.stdout_handle,
            SEAL_PROC_NO_HANDLE, 0, 0, 50000000, &events, &ready_raw);
        CHECK(ready_status == 1);
        CHECK(events == 0);
        uint64_t group =
            spawned.control != 0 ? spawned.control : spawned.process;
        CHECK(seal_proc_v1_kill(spawned.process, group, 1, &raw) == 0);
        CHECK(wait_and_release(&spawned, 10, &wait, &raw) == 0);
#if defined(_WIN32)
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 1);
#else
        CHECK(wait.has_signal == 1 && wait.signal == (uint32_t)SIGKILL);
#endif
    }

    buffer_free(&out);
    buffer_free(&err);
    args_free(&args);
    env_free(&env);
}

#if !defined(_WIN32)
static void sigalrm_noop(int signal_number) {
    (void)signal_number;
}

static void test_interrupted_wait_ready(void) {
    ArgsBuilder args = {{NULL, 0, 0}, 0};
    EnvBuilder env = {{NULL, 0, 0}, 0, 1};
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = sigalrm_noop;
    sigemptyset(&action.sa_mask);
    action.sa_flags = 0;
    struct sigaction previous;
    CHECK(sigaction(SIGALRM, &action, &previous) == 0);
    struct itimerval timer;
    memset(&timer, 0, sizeof(timer));
    timer.it_value.tv_usec = 10000;
    timer.it_interval.tv_usec = 10000;
    CHECK(setitimer(ITIMER_REAL, &timer, NULL) == 0);
    for (int use_ready = 0; use_ready < 2; use_ready++) {
        args_reset(&args);
        args_add_str(&args, "sleep");
        args_add_str(&args, "120");
        SealProcSpawned spawned;
        int32_t raw = 0;
        int32_t status = spawn_core(
            self_path, strlen(self_path), &args, &env, NULL, 0, 0,
            SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL,
            SEAL_PROC_NO_HANDLE, SEAL_PROC_STDIO_NULL, SEAL_PROC_NO_HANDLE,
            &spawned, &raw);
        CHECK(status == 0);
        if (status != 0) {
            continue;
        }
        if (use_ready) {
            uint32_t events = 0;
            int32_t ready_raw = 0;
            int32_t ready_status = seal_proc_v1_ready(
                spawned.process, SEAL_PROC_NO_HANDLE, SEAL_PROC_NO_HANDLE,
                SEAL_PROC_NO_HANDLE, 0, 5, 0, &events, &ready_raw);
            CHECK(ready_status == 0);
            CHECK((events & SEAL_PROC_EVENT_EXITED) != 0);
        }
        SealProcWait wait;
        int32_t wait_raw = 0;
        int32_t wait_status =
            seal_proc_v1_wait(spawned.process, 5, 0, &wait, &wait_raw);
        CHECK(wait_status == 0);
        CHECK(wait.has_exit_code == 1 && wait.exit_code == 0);
        int32_t release_raw = 0;
        CHECK(seal_proc_v1_release(spawned.process, spawned.control, 0,
                                   &release_raw) == 0);
    }
    struct itimerval disable;
    memset(&disable, 0, sizeof(disable));
    CHECK(setitimer(ITIMER_REAL, &disable, NULL) == 0);
    CHECK(sigaction(SIGALRM, &previous, NULL) == 0);
    args_free(&args);
    env_free(&env);
}
#endif

static int run_parent_tests(void) {
    if (make_temp_root() != 0) {
        fprintf(stderr, "cannot create the test temporary directory\n");
        return 1;
    }
    test_spawn_validation();
    test_argv_round_trip();
    test_environment();
    test_cwd_and_path();
    test_stdio_and_capture();
    test_capture_extended();
#if !defined(_WIN32)
    test_interrupted_wait_ready();
#endif
    test_file_stdio();
    test_exit_and_waits();
    test_process_tree();
    test_detach();
    test_spawn_failures();
    test_cleanup_loop();
    cleanup_temp_root();
    if (failures != 0) {
        fprintf(stderr, "%d process ABI check(s) failed\n", failures);
        return 1;
    }
    printf("process ABI: ok\n");
    return 0;
}

int main(int argc, char **argv) {
    (void)argc;
    (void)argv;
#if defined(_WIN32)
    init_windows_arguments();
#else
    init_posix_arguments(argc, argv);
#endif
    seal_args_init(argc, argv);
    if (harness_argc >= 2) {
        return run_child();
    }
    return run_parent_tests();
}
