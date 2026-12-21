/*
 * POSIX process backend for the Seal runtime, version 1.
 *
 * Every temporary string, environment block, and PATH candidate is built in
 * the parent before fork. The child performs only async-signal-safe operations:
 * setpgid, sigaction, dup2, chdir, execve, write to the error pipe, and _exit.
 * A failed setup or exec sends {stage, errno} through the close-on-exec error
 * pipe, exits, and is reaped by the parent before spawn returns.
 */

#if !defined(_XOPEN_SOURCE)
#define _XOPEN_SOURCE 700
#endif

#if !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "seal_rt.h"
#include "process_internal.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

/* The process environment table, as the C startup code leaves it. */
extern char **environ;

/* Child setup failure stages carried by the error pipe. */
#define SEAL_UNIX_STAGE_SETPGID 1
#define SEAL_UNIX_STAGE_SIGPIPE 2
#define SEAL_UNIX_STAGE_STDIO 3
#define SEAL_UNIX_STAGE_CWD 4
#define SEAL_UNIX_STAGE_EXEC 5

#define SEAL_UNIX_POLL_SLICE_NS ((int64_t)5000000)
#define SEAL_UNIX_MAX_WAIT_SLICE_NS ((int64_t)5000000)

#if defined(WCOREDUMP)
#define SEAL_UNIX_WCOREDUMP(status) WCOREDUMP(status)
#elif defined(__linux__)
#define SEAL_UNIX_WCOREDUMP(status) (((status) & 0x80) != 0)
#else
#define SEAL_UNIX_WCOREDUMP(status) 0
#endif

typedef struct SealUnixChildFailure {
    int32_t stage;
    int32_t error;
} SealUnixChildFailure;

static void seal_unix_note_error(int32_t *raw_error, int32_t value) {
    if (raw_error != NULL) {
        *raw_error = value;
    }
}

static int32_t seal_unix_errno_status(int error, int32_t *raw_error) {
    seal_unix_note_error(raw_error, error);
    switch (error) {
    case ENOENT:
        return SEAL_PROC_KIND_NOT_FOUND;
    case ENOTDIR:
        return SEAL_PROC_KIND_NOT_DIRECTORY;
    case EACCES:
    case EPERM:
        return SEAL_PROC_KIND_PERMISSION_DENIED;
    case EEXIST:
        return SEAL_PROC_KIND_ALREADY_EXISTS;
    case EINVAL:
    case ENAMETOOLONG:
    case ELOOP:
    case EBADF:
    case E2BIG:
    case EFAULT:
        return SEAL_PROC_KIND_INVALID_INPUT;
    case EINTR:
        return SEAL_PROC_KIND_INTERRUPTED;
    case EAGAIN:
#if defined(EWOULDBLOCK) && EWOULDBLOCK != EAGAIN
    case EWOULDBLOCK:
#endif
        return SEAL_PROC_KIND_WOULD_BLOCK;
    case ENOTEMPTY:
        return SEAL_PROC_KIND_DIRECTORY_NOT_EMPTY;
    case EISDIR:
        return SEAL_PROC_KIND_IS_DIRECTORY;
    case EXDEV:
        return SEAL_PROC_KIND_CROSSES_DEVICES;
    case EROFS:
        return SEAL_PROC_KIND_READ_ONLY;
    case ENOSPC:
#if defined(EDQUOT)
    case EDQUOT:
#endif
        return SEAL_PROC_KIND_STORAGE_FULL;
    case EFBIG:
        return SEAL_PROC_KIND_FILE_TOO_LARGE;
    case ENOSYS:
    case EOPNOTSUPP:
#if defined(ENOTSUP) && ENOTSUP != EOPNOTSUPP
    case ENOTSUP:
#endif
        return SEAL_PROC_KIND_UNSUPPORTED;
    case ENOMEM:
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    case ENOEXEC:
        return SEAL_PROC_KIND_INVALID_DATA;
    case ESRCH:
    case ECHILD:
        return SEAL_PROC_KIND_NOT_FOUND;
    case EPIPE:
        return SEAL_PROC_KIND_UNEXPECTED_EOF;
    default:
        return SEAL_PROC_KIND_OTHER;
    }
}

static char *seal_unix_copy_bytes(const uint8_t *data, size_t length) {
    if (length == SIZE_MAX) {
        return NULL;
    }
    char *copy = (char *)malloc(length + 1);
    if (copy == NULL) {
        return NULL;
    }
    if (length != 0) {
        memcpy(copy, data, length);
    }
    copy[length] = '\0';
    return copy;
}

typedef struct SealUnixStrings {
    char **items;
    size_t count;
    size_t capacity;
} SealUnixStrings;

static void seal_unix_strings_free(SealUnixStrings *list) {
    if (list->items != NULL) {
        for (size_t index = 0; index < list->count; index++) {
            free(list->items[index]);
        }
        free(list->items);
    }
    list->items = NULL;
    list->count = 0;
    list->capacity = 0;
}

static int seal_unix_strings_ensure(SealUnixStrings *list) {
    if (list->count > SIZE_MAX - 2) {
        return -1;
    }
    if (list->capacity >= list->count + 2) {
        list->items[list->count] = NULL;
        return 0;
    }
    size_t needed = list->count + 2;
    size_t capacity = list->capacity == 0 ? 8 : list->capacity;
    while (capacity < needed) {
        if (capacity > SIZE_MAX / 2) {
            capacity = needed;
            break;
        }
        capacity *= 2;
    }
    if (capacity > SIZE_MAX / sizeof(char *)) {
        return -1;
    }
    char **items = (char **)realloc(list->items, capacity * sizeof(char *));
    if (items == NULL) {
        return -1;
    }
    list->items = items;
    list->capacity = capacity;
    list->items[list->count] = NULL;
    return 0;
}

static int seal_unix_strings_add(SealUnixStrings *list, char *text) {
    if (seal_unix_strings_ensure(list) != 0) {
        return -1;
    }
    list->items[list->count] = text;
    list->count++;
    list->items[list->count] = NULL;
    return 0;
}

static void seal_unix_strings_remove_at(SealUnixStrings *list, size_t index) {
    free(list->items[index]);
    if (index + 1 < list->count) {
        memmove(&list->items[index], &list->items[index + 1],
                (list->count - index - 1) * sizeof(char *));
    }
    list->count--;
    list->items[list->count] = NULL;
}

static int seal_unix_env_matches(const char *entry, const uint8_t *name,
                                 size_t name_length) {
    size_t entry_length = strlen(entry);
    return entry_length > name_length && entry[name_length] == '=' &&
           memcmp(entry, name, name_length) == 0;
}

/* Removes every entry whose name matches `name` byte-exactly. */
static void seal_unix_env_remove(SealUnixStrings *env, const uint8_t *name,
                                 size_t name_length) {
    size_t index = 0;
    while (index < env->count) {
        if (seal_unix_env_matches(env->items[index], name, name_length)) {
            seal_unix_strings_remove_at(env, index);
        } else {
            index++;
        }
    }
}

/* Finds the first environment entry for `name` and returns its value slice. */
static int seal_unix_env_find(const SealUnixStrings *env, const char *name,
                              size_t name_length, const char **value,
                              size_t *value_length) {
    for (size_t index = 0; index < env->count; index++) {
        const char *entry = env->items[index];
        size_t entry_length = strlen(entry);
        if (entry_length > name_length && entry[name_length] == '=' &&
            memcmp(entry, name, name_length) == 0) {
            *value = entry + name_length + 1;
            *value_length = entry_length - name_length - 1;
            return 1;
        }
    }
    return 0;
}

static int seal_unix_program_has_separator(const uint8_t *program,
                                           size_t length) {
    return memchr(program, '/', length) != NULL;
}

static int seal_unix_add_candidate(SealUnixStrings *candidates,
                                   const char *directory, size_t directory_length,
                                   const uint8_t *program, size_t program_length) {
    if (directory_length == 0) {
        char *copy = seal_unix_copy_bytes(program, program_length);
        if (copy == NULL) {
            return SEAL_PROC_KIND_OUT_OF_MEMORY;
        }
        if (seal_unix_strings_add(candidates, copy) != 0) {
            free(copy);
            return SEAL_PROC_KIND_OUT_OF_MEMORY;
        }
        return 0;
    }
    int needs_slash = directory[directory_length - 1] != '/';
    size_t slash = needs_slash ? 1 : 0;
    if (directory_length > SIZE_MAX - slash - program_length - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    size_t total = directory_length + slash + program_length;
    char *copy = (char *)malloc(total + 1);
    if (copy == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    memcpy(copy, directory, directory_length);
    if (needs_slash) {
        copy[directory_length] = '/';
    }
    memcpy(copy + directory_length + slash, program, program_length);
    copy[total] = '\0';
    if (seal_unix_strings_add(candidates, copy) != 0) {
        free(copy);
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    return 0;
}

/* Builds PATH candidates for a bare program name. */
static int32_t seal_unix_build_path_candidates(const SealProcRequest *request,
                                               const SealUnixStrings *env,
                                               SealUnixStrings *candidates) {
    const char *path = NULL;
    size_t path_length = 0;
    char *default_path = NULL;
    if (!seal_unix_env_find(env, "PATH", 4, &path, &path_length)) {
#if defined(_CS_PATH)
        size_t needed = confstr(_CS_PATH, NULL, 0);
        if (needed > 0) {
            default_path = (char *)malloc(needed);
            if (default_path == NULL) {
                return SEAL_PROC_KIND_OUT_OF_MEMORY;
            }
            if (confstr(_CS_PATH, default_path, needed) == 0) {
                free(default_path);
                default_path = NULL;
            }
        }
#endif
        if (default_path == NULL) {
            const char *fallback = "/bin:/usr/bin";
            size_t fallback_length = strlen(fallback);
            default_path = seal_unix_copy_bytes(
                (const uint8_t *)fallback, fallback_length);
            if (default_path == NULL) {
                return SEAL_PROC_KIND_OUT_OF_MEMORY;
            }
        }
        path = default_path;
        path_length = strlen(path);
    }

    size_t start = 0;
    for (;;) {
        size_t end = start;
        while (end < path_length && path[end] != ':') {
            end++;
        }
        int32_t status = seal_unix_add_candidate(
            candidates, path + start, end - start, request->program,
            request->program_length);
        if (status != 0) {
            free(default_path);
            return status;
        }
        if (end == path_length) {
            break;
        }
        start = end + 1;
    }
    free(default_path);
    return 0;
}

static int seal_unix_dup_cloexec(int fd, int minimum) {
#if defined(F_DUPFD_CLOEXEC)
    return fcntl(fd, F_DUPFD_CLOEXEC, minimum);
#else
    int duplicate = fcntl(fd, F_DUPFD, minimum);
    if (duplicate < 0) {
        return -1;
    }
    if (fcntl(duplicate, F_SETFD, FD_CLOEXEC) != 0) {
        int error = errno;
        close(duplicate);
        errno = error;
        return -1;
    }
    return duplicate;
#endif
}

/*
 * Moves an internal descriptor above descriptors 0..2 and marks it
 * close-on-exec. Keeping internal descriptors out of 0..2 preserves exactly
 * which standard streams the parent had open for INHERIT streams.
 */
static int seal_unix_normalize_fd(int *fd) {
    if (*fd <= STDERR_FILENO) {
        int moved = seal_unix_dup_cloexec(*fd, STDERR_FILENO + 1);
        if (moved < 0) {
            return -1;
        }
        close(*fd);
        *fd = moved;
        return 0;
    }
    if (fcntl(*fd, F_SETFD, FD_CLOEXEC) != 0) {
        return -1;
    }
    return 0;
}

static int seal_unix_create_pipe_pair(int fds[2]) {
    if (pipe(fds) != 0) {
        return errno;
    }
    if (seal_unix_normalize_fd(&fds[0]) != 0 ||
        seal_unix_normalize_fd(&fds[1]) != 0) {
        int error = errno;
        if (fds[0] >= 0) {
            close(fds[0]);
        }
        if (fds[1] >= 0) {
            close(fds[1]);
        }
        fds[0] = -1;
        fds[1] = -1;
        return error;
    }
    return 0;
}

static void seal_unix_close_fds(int child_sources[3], int parent_pipes[3],
                                int error_pipe[2]) {
    for (size_t index = 0; index < 3; index++) {
        if (child_sources[index] >= 0) {
            close(child_sources[index]);
            child_sources[index] = -1;
        }
        if (parent_pipes[index] >= 0) {
            close(parent_pipes[index]);
            parent_pipes[index] = -1;
        }
    }
    if (error_pipe[0] >= 0) {
        close(error_pipe[0]);
        error_pipe[0] = -1;
    }
    if (error_pipe[1] >= 0) {
        close(error_pipe[1]);
        error_pipe[1] = -1;
    }
}

static void seal_unix_child_fail(int error_fd, int32_t stage, int error) {
    SealUnixChildFailure failure;
    failure.stage = stage;
    failure.error = error;
    const uint8_t *bytes = (const uint8_t *)&failure;
    size_t remaining = sizeof(failure);
    while (remaining > 0) {
        ssize_t written = write(error_fd, bytes, remaining);
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        if (written == 0) {
            break;
        }
        bytes += (size_t)written;
        remaining -= (size_t)written;
    }
    _exit(127);
}

static int seal_unix_waitpid(pid_t pid, int *status, int options) {
    for (;;) {
        pid_t result = waitpid(pid, status, options);
        if (result < 0 && errno == EINTR) {
            continue;
        }
        return result < 0 ? -1 : (int)result;
    }
}

static void seal_unix_reap_child(pid_t pid) {
    int status = 0;
    (void)seal_unix_waitpid(pid, &status, 0);
}

static int seal_unix_prepare_stdio(const SealProcRequest *request,
                                   int child_sources[3], int parent_pipes[3],
                                   int32_t *raw_error) {
    for (size_t index = 0; index < 3; index++) {
        uint32_t mode = request->stdio_modes[index];
        if (mode == SEAL_PROC_STDIO_INHERIT) {
            child_sources[index] = -1;
            continue;
        }
        if (mode == SEAL_PROC_STDIO_NULL) {
            int fd = open("/dev/null", O_RDWR);
            if (fd < 0) {
                return seal_unix_errno_status(errno, raw_error);
            }
            if (seal_unix_normalize_fd(&fd) != 0) {
                int error = errno;
                close(fd);
                return seal_unix_errno_status(error, raw_error);
            }
            child_sources[index] = fd;
            continue;
        }
        if (mode == SEAL_PROC_STDIO_FILE) {
            uint64_t handle = request->stdio_files[index];
            if (handle > (uint64_t)INT32_MAX) {
                return SEAL_PROC_KIND_INVALID_INPUT;
            }
            int moved = seal_unix_dup_cloexec((int)handle, STDERR_FILENO + 1);
            if (moved < 0) {
                return seal_unix_errno_status(errno, raw_error);
            }
            child_sources[index] = moved;
            continue;
        }
        int fds[2] = {-1, -1};
        int error = seal_unix_create_pipe_pair(fds);
        if (error != 0) {
            return seal_unix_errno_status(error, raw_error);
        }
        if (index == 0) {
            child_sources[0] = fds[0];
            parent_pipes[0] = fds[1];
        } else {
            child_sources[index] = fds[1];
            parent_pipes[index] = fds[0];
        }
    }
    return 0;
}

int32_t seal_proc_platform_spawn(const SealProcRequest *request,
                                 SealProcSpawned *out, int32_t *raw_error) {
    SealUnixStrings argv = {NULL, 0, 0};
    SealUnixStrings env = {NULL, 0, 0};
    SealUnixStrings candidates = {NULL, 0, 0};
    char *cwd_copy = NULL;
    int child_sources[3] = {-1, -1, -1};
    int parent_pipes[3] = {-1, -1, -1};
    int error_pipe[2] = {-1, -1};
    int32_t status = 0;
    int error_code = 0;

    if (request->argument_count > SIZE_MAX - 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }

    char *program_copy =
        seal_unix_copy_bytes(request->program, request->program_length);
    if (program_copy == NULL ||
        seal_unix_strings_add(&argv, program_copy) != 0) {
        free(program_copy);
        status = SEAL_PROC_KIND_OUT_OF_MEMORY;
        goto done;
    }
    for (size_t index = 0; index < request->argument_count; index++) {
        char *argument = seal_unix_copy_bytes(
            request->arguments[index].data, request->arguments[index].length);
        if (argument == NULL || seal_unix_strings_add(&argv, argument) != 0) {
            free(argument);
            status = SEAL_PROC_KIND_OUT_OF_MEMORY;
            goto done;
        }
    }

    if (request->env_inherit != 0 && environ != NULL) {
        for (char **entry = environ; *entry != NULL; entry++) {
            size_t length = strlen(*entry);
            char *copy = seal_unix_copy_bytes((const uint8_t *)*entry, length);
            if (copy == NULL || seal_unix_strings_add(&env, copy) != 0) {
                free(copy);
                status = SEAL_PROC_KIND_OUT_OF_MEMORY;
                goto done;
            }
        }
    }
    for (size_t index = 0; index < request->environment_count; index++) {
        const SealProcEnvOp *operation = &request->environment[index];
        seal_unix_env_remove(&env, operation->name.data,
                             operation->name.length);
        if (operation->op == SEAL_PROC_ENV_REMOVE) {
            continue;
        }
        if (operation->name.length >
            SIZE_MAX - 1 - operation->value.length) {
            status = SEAL_PROC_KIND_INVALID_INPUT;
            goto done;
        }
        size_t total = operation->name.length + 1 + operation->value.length;
        char *entry = (char *)malloc(total + 1);
        if (entry == NULL) {
            status = SEAL_PROC_KIND_OUT_OF_MEMORY;
            goto done;
        }
        memcpy(entry, operation->name.data, operation->name.length);
        entry[operation->name.length] = '=';
        if (operation->value.length != 0) {
            memcpy(entry + operation->name.length + 1, operation->value.data,
                   operation->value.length);
        }
        entry[total] = '\0';
        if (seal_unix_strings_add(&env, entry) != 0) {
            free(entry);
            status = SEAL_PROC_KIND_OUT_OF_MEMORY;
            goto done;
        }
    }
    if (seal_unix_strings_ensure(&env) != 0) {
        status = SEAL_PROC_KIND_OUT_OF_MEMORY;
        goto done;
    }

    if (seal_unix_program_has_separator(request->program,
                                        request->program_length)) {
        status = seal_unix_add_candidate(&candidates, "", 0, request->program,
                                         request->program_length);
        if (status != 0) {
            goto done;
        }
    } else {
        status = seal_unix_build_path_candidates(request, &env, &candidates);
        if (status != 0) {
            goto done;
        }
    }
    if (seal_unix_strings_ensure(&argv) != 0 ||
        seal_unix_strings_ensure(&candidates) != 0) {
        status = SEAL_PROC_KIND_OUT_OF_MEMORY;
        goto done;
    }

    if (request->has_cwd) {
        cwd_copy =
            seal_unix_copy_bytes(request->cwd, request->cwd_length);
        if (cwd_copy == NULL) {
            status = SEAL_PROC_KIND_OUT_OF_MEMORY;
            goto done;
        }
    }

    status = seal_unix_prepare_stdio(request, child_sources, parent_pipes,
                                     raw_error);
    if (status != 0) {
        goto done;
    }
    error_code = seal_unix_create_pipe_pair(error_pipe);
    if (error_code != 0) {
        status = seal_unix_errno_status(error_code, raw_error);
        goto done;
    }

    struct sigaction sigpipe_action;
    memset(&sigpipe_action, 0, sizeof(sigpipe_action));
    sigpipe_action.sa_handler = SIG_DFL;
    if (sigemptyset(&sigpipe_action.sa_mask) != 0) {
        error_code = errno;
        status = seal_unix_errno_status(error_code, raw_error);
        goto done;
    }

    pid_t pid = fork();
    if (pid < 0) {
        error_code = errno;
        status = seal_unix_errno_status(error_code, raw_error);
        goto done;
    }
    if (pid == 0) {
        if (error_pipe[0] >= 0) {
            close(error_pipe[0]);
        }
        if (setpgid(0, 0) != 0) {
            seal_unix_child_fail(error_pipe[1], SEAL_UNIX_STAGE_SETPGID,
                                 errno);
        }
        if (sigaction(SIGPIPE, &sigpipe_action, NULL) != 0) {
            seal_unix_child_fail(error_pipe[1], SEAL_UNIX_STAGE_SIGPIPE,
                                 errno);
        }
        for (size_t index = 0; index < 3; index++) {
            if (child_sources[index] >= 0 &&
                dup2(child_sources[index], (int)index) < 0) {
                seal_unix_child_fail(error_pipe[1], SEAL_UNIX_STAGE_STDIO,
                                     errno);
            }
        }
        if (cwd_copy != NULL && chdir(cwd_copy) != 0) {
            seal_unix_child_fail(error_pipe[1], SEAL_UNIX_STAGE_CWD, errno);
        }
        int permission_error = 0;
        int other_error = 0;
        int not_found_error = 0;
        for (size_t index = 0; index < candidates.count; index++) {
            execve(candidates.items[index], argv.items, env.items);
            int error = errno;
            if (error == EACCES || error == EPERM) {
                if (permission_error == 0) {
                    permission_error = error;
                }
            } else if (error == ENOENT || error == ENOTDIR) {
                if (not_found_error == 0) {
                    not_found_error = error;
                }
            } else if (other_error == 0) {
                other_error = error;
            }
        }
        int final_error = ENOENT;
        if (permission_error != 0) {
            final_error = permission_error;
        } else if (other_error != 0) {
            final_error = other_error;
        } else if (not_found_error != 0) {
            final_error = not_found_error;
        }
        seal_unix_child_fail(error_pipe[1], SEAL_UNIX_STAGE_EXEC,
                             final_error);
    }

    (void)setpgid(pid, pid);
    for (size_t index = 0; index < 3; index++) {
        if (child_sources[index] >= 0) {
            close(child_sources[index]);
            child_sources[index] = -1;
        }
    }
    if (error_pipe[1] >= 0) {
        close(error_pipe[1]);
        error_pipe[1] = -1;
    }

    uint8_t failure_bytes[sizeof(SealUnixChildFailure)];
    size_t received = 0;
    int read_error = 0;
    while (received < sizeof(failure_bytes)) {
        ssize_t count =
            read(error_pipe[0], failure_bytes + received,
                 sizeof(failure_bytes) - received);
        if (count < 0) {
            if (errno == EINTR) {
                continue;
            }
            read_error = errno;
            break;
        }
        if (count == 0) {
            break;
        }
        received += (size_t)count;
    }
    close(error_pipe[0]);
    error_pipe[0] = -1;

    if (read_error != 0 || received != 0) {
        if (read_error == 0 && received != sizeof(failure_bytes)) {
            read_error = EIO;
        }
        if (received == 0 && read_error != 0) {
            (void)kill(pid, SIGKILL);
        }
        seal_unix_reap_child(pid);
        for (size_t index = 0; index < 3; index++) {
            if (parent_pipes[index] >= 0) {
                close(parent_pipes[index]);
                parent_pipes[index] = -1;
            }
        }
        if (read_error == 0) {
            SealUnixChildFailure failure;
            memset(&failure, 0, sizeof(failure));
            memcpy(&failure, failure_bytes,
                   received < sizeof(failure) ? received : sizeof(failure));
            read_error = failure.error != 0 ? failure.error : EIO;
        }
        status = seal_unix_errno_status(read_error, raw_error);
        goto done;
    }

    out->process = (uint64_t)pid;
    out->control = 0;
    out->pid = (uint32_t)pid;
    out->stdin_handle = parent_pipes[0] >= 0
                            ? (uint64_t)(uint32_t)parent_pipes[0]
                            : SEAL_PROC_NO_HANDLE;
    out->stdout_handle = parent_pipes[1] >= 0
                             ? (uint64_t)(uint32_t)parent_pipes[1]
                             : SEAL_PROC_NO_HANDLE;
    out->stderr_handle = parent_pipes[2] >= 0
                             ? (uint64_t)(uint32_t)parent_pipes[2]
                             : SEAL_PROC_NO_HANDLE;
    for (size_t index = 0; index < 3; index++) {
        parent_pipes[index] = -1;
    }
    status = 0;

done:
    seal_unix_close_fds(child_sources, parent_pipes, error_pipe);
    seal_unix_strings_free(&argv);
    seal_unix_strings_free(&env);
    seal_unix_strings_free(&candidates);
    free(cwd_copy);
    return status;
}

typedef struct SealUnixTimeout {
    int infinite;
    struct timespec deadline;
} SealUnixTimeout;

static int seal_unix_timeout_prepare(int64_t seconds, int32_t nanos,
                                     SealUnixTimeout *timeout) {
    memset(timeout, 0, sizeof(*timeout));
    if (seconds < 0) {
        timeout->infinite = 1;
        return 0;
    }
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
        return errno;
    }
    int64_t total_nanos = (int64_t)nanos;
    int64_t now_seconds = (int64_t)now.tv_sec;
    int64_t now_nanos = (int64_t)now.tv_nsec + total_nanos;
    int64_t carry = now_nanos / 1000000000LL;
    now_nanos %= 1000000000LL;
    if (seconds > INT64_MAX - now_seconds - carry) {
        timeout->deadline.tv_sec = (time_t)INT64_MAX;
        timeout->deadline.tv_nsec = 999999999L;
        return 0;
    }
    timeout->deadline.tv_sec = (time_t)(seconds + now_seconds + carry);
    timeout->deadline.tv_nsec = (long)now_nanos;
    return 0;
}

static int seal_unix_remaining_ns(const SealUnixTimeout *timeout,
                                  int64_t *remaining_ns) {
    if (timeout->infinite) {
        *remaining_ns = INT64_MAX;
        return 0;
    }
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
        return errno;
    }
    int64_t seconds =
        (int64_t)timeout->deadline.tv_sec - (int64_t)now.tv_sec;
    int64_t nanos =
        (int64_t)timeout->deadline.tv_nsec - (int64_t)now.tv_nsec;
    if (seconds > 9223372035LL) {
        *remaining_ns = INT64_MAX;
    } else if (seconds < -9223372035LL) {
        *remaining_ns = INT64_MIN;
    } else {
        *remaining_ns = seconds * 1000000000LL + nanos;
    }
    return 0;
}

static int seal_unix_sleep_slice(int64_t slice_ns) {
    if (slice_ns > SEAL_UNIX_MAX_WAIT_SLICE_NS) {
        slice_ns = SEAL_UNIX_MAX_WAIT_SLICE_NS;
    }
    if (slice_ns <= 0) {
        return 0;
    }
    struct timespec request;
    request.tv_sec = (time_t)(slice_ns / 1000000000LL);
    request.tv_nsec = (long)(slice_ns % 1000000000LL);
    while (nanosleep(&request, &request) != 0) {
        if (errno != EINTR) {
            return errno;
        }
    }
    return 0;
}

static void seal_unix_fill_wait(int status, SealProcWait *out_wait) {
    memset(out_wait, 0, sizeof(*out_wait));
    if (WIFEXITED(status)) {
        out_wait->state = SEAL_PROC_WAIT_STATE_EXITED;
        out_wait->has_exit_code = 1;
        out_wait->exit_code = (uint32_t)WEXITSTATUS(status);
    } else if (WIFSIGNALED(status)) {
        out_wait->state = SEAL_PROC_WAIT_STATE_EXITED;
        out_wait->has_signal = 1;
        out_wait->signal = (uint32_t)WTERMSIG(status);
        out_wait->core_dumped = SEAL_UNIX_WCOREDUMP(status) ? 1 : 0;
    } else {
        out_wait->state = SEAL_PROC_WAIT_STATE_EXITED;
    }
}

int32_t seal_proc_platform_wait(uint64_t process, int64_t timeout_seconds,
                                int32_t timeout_nanos, SealProcWait *out_wait,
                                int32_t *raw_error) {
    if (process == 0 || process > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    pid_t pid = (pid_t)process;
    memset(out_wait, 0, sizeof(*out_wait));
    SealUnixTimeout timeout;
    int error =
        seal_unix_timeout_prepare(timeout_seconds, timeout_nanos, &timeout);
    if (error != 0) {
        return seal_unix_errno_status(error, raw_error);
    }
    if (timeout.infinite) {
        int status = 0;
        pid_t result;
        do {
            result = waitpid(pid, &status, 0);
        } while (result < 0 && errno == EINTR);
        if (result < 0) {
            return seal_unix_errno_status(errno, raw_error);
        }
        seal_unix_fill_wait(status, out_wait);
        return 0;
    }
    for (;;) {
        int status = 0;
        pid_t result = waitpid(pid, &status, WNOHANG);
        if (result < 0) {
            if (errno == EINTR) {
                continue;
            }
            return seal_unix_errno_status(errno, raw_error);
        }
        if (result == pid) {
            seal_unix_fill_wait(status, out_wait);
            return 0;
        }
        int64_t remaining = 0;
        error = seal_unix_remaining_ns(&timeout, &remaining);
        if (error != 0) {
            return seal_unix_errno_status(error, raw_error);
        }
        if (remaining <= 0) {
            memset(out_wait, 0, sizeof(*out_wait));
            return 1;
        }
        int64_t slice = remaining < SEAL_UNIX_POLL_SLICE_NS
                            ? remaining
                            : SEAL_UNIX_POLL_SLICE_NS;
        error = seal_unix_sleep_slice(slice);
        if (error != 0) {
            return seal_unix_errno_status(error, raw_error);
        }
    }
}

#if defined(WNOWAIT)
static int seal_unix_process_exited(pid_t pid, int *exited, int *error) {
    siginfo_t info;
    memset(&info, 0, sizeof(info));
    for (;;) {
        if (waitid(P_PID, (id_t)pid, &info, WEXITED | WNOHANG | WNOWAIT) == 0) {
            *exited = info.si_pid == pid ? 1 : 0;
            return 0;
        }
        if (errno == EINTR) {
            continue;
        }
        *error = errno;
        return -1;
    }
}
#endif

static int seal_unix_poll_pipes(uint64_t stdout_handle,
                                uint64_t stderr_handle,
                                uint64_t stdin_handle, uint32_t want_write,
                                int timeout_ms, uint32_t *out_events,
                                int32_t *raw_error) {
    struct pollfd fds[3];
    uint32_t bits[3];
    nfds_t count = 0;
    if (stdout_handle != SEAL_PROC_NO_HANDLE) {
        if (stdout_handle > (uint64_t)INT32_MAX) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        fds[count].fd = (int)stdout_handle;
        fds[count].events = POLLIN;
        fds[count].revents = 0;
        bits[count] = SEAL_PROC_EVENT_STDOUT_READABLE;
        count++;
    }
    if (stderr_handle != SEAL_PROC_NO_HANDLE) {
        if (stderr_handle > (uint64_t)INT32_MAX) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        fds[count].fd = (int)stderr_handle;
        fds[count].events = POLLIN;
        fds[count].revents = 0;
        bits[count] = SEAL_PROC_EVENT_STDERR_READABLE;
        count++;
    }
    if (want_write != 0 && stdin_handle != SEAL_PROC_NO_HANDLE) {
        if (stdin_handle > (uint64_t)INT32_MAX) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        fds[count].fd = (int)stdin_handle;
        fds[count].events = POLLOUT;
        fds[count].revents = 0;
        bits[count] = SEAL_PROC_EVENT_STDIN_WRITABLE;
        count++;
    }
    if (count == 0) {
        if (timeout_ms > 0) {
            int error = seal_unix_sleep_slice(
                (int64_t)timeout_ms * 1000000LL);
            if (error != 0) {
                return seal_unix_errno_status(error, raw_error);
            }
        }
        return 0;
    }
    int result;
    do {
        result = poll(fds, count, timeout_ms);
    } while (result < 0 && errno == EINTR);
    if (result < 0) {
        return seal_unix_errno_status(errno, raw_error);
    }
    if (result == 0) {
        return 0;
    }
    for (nfds_t index = 0; index < count; index++) {
        short revents = fds[index].revents;
        if (revents == 0) {
            continue;
        }
        if ((revents & POLLNVAL) != 0) {
            seal_unix_note_error(raw_error, EBADF);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        uint32_t bit = bits[index];
        if (bit == SEAL_PROC_EVENT_STDIN_WRITABLE) {
            if ((revents & (POLLOUT | POLLERR | POLLHUP)) != 0) {
                *out_events |= bit;
            }
        } else if ((revents & (POLLIN | POLLHUP | POLLERR)) != 0) {
            *out_events |= bit;
        }
    }
    return 0;
}

int32_t seal_proc_platform_ready(uint64_t process, uint64_t stdin_handle,
                                 uint64_t stdout_handle,
                                 uint64_t stderr_handle, uint32_t want_write,
                                 int64_t timeout_seconds,
                                 int32_t timeout_nanos, uint32_t *out_events,
                                 int32_t *raw_error) {
#if !defined(WNOWAIT)
    (void)process;
    (void)stdin_handle;
    (void)stdout_handle;
    (void)stderr_handle;
    (void)want_write;
    (void)timeout_seconds;
    (void)timeout_nanos;
    (void)out_events;
    (void)raw_error;
    return SEAL_PROC_KIND_UNSUPPORTED;
#else
    if (process > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (stdin_handle != SEAL_PROC_NO_HANDLE &&
        stdin_handle > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (stdout_handle != SEAL_PROC_NO_HANDLE &&
        stdout_handle > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (stderr_handle != SEAL_PROC_NO_HANDLE &&
        stderr_handle > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    pid_t pid = (pid_t)process;
    *out_events = 0;
    SealUnixTimeout timeout;
    int error =
        seal_unix_timeout_prepare(timeout_seconds, timeout_nanos, &timeout);
    if (error != 0) {
        return seal_unix_errno_status(error, raw_error);
    }
    for (;;) {
        int exited = 0;
        if (process != 0) {
            if (seal_unix_process_exited(pid, &exited, &error) != 0) {
                return seal_unix_errno_status(error, raw_error);
            }
        }
        uint32_t events = 0;
        if (exited) {
            events |= SEAL_PROC_EVENT_EXITED;
            error = seal_unix_poll_pipes(stdout_handle, stderr_handle,
                                         stdin_handle, want_write, 0, &events,
                                         raw_error);
            if (error != 0) {
                *out_events = 0;
                return error;
            }
            *out_events = events;
            return 0;
        }
        error = seal_unix_poll_pipes(stdout_handle, stderr_handle,
                                     stdin_handle, want_write, 0, &events,
                                     raw_error);
        if (error != 0) {
            *out_events = 0;
            return error;
        }
        if (events != 0) {
            *out_events = events;
            return 0;
        }
        int64_t remaining = 0;
        error = seal_unix_remaining_ns(&timeout, &remaining);
        if (error != 0) {
            return seal_unix_errno_status(error, raw_error);
        }
        if (remaining <= 0) {
            *out_events = 0;
            return 1;
        }
        int64_t slice = remaining < SEAL_UNIX_POLL_SLICE_NS
                            ? remaining
                            : SEAL_UNIX_POLL_SLICE_NS;
        int64_t timeout_ms = (slice + 999999) / 1000000;
        if (timeout_ms < 1) {
            timeout_ms = 1;
        }
        events = 0;
        error = seal_unix_poll_pipes(stdout_handle, stderr_handle,
                                     stdin_handle, want_write,
                                     (int)timeout_ms, &events, raw_error);
        if (error != 0) {
            *out_events = 0;
            return error;
        }
        if (events != 0) {
            *out_events = events;
            return 0;
        }
    }
#endif
}

static int32_t seal_unix_signal_process(uint64_t process, uint64_t group,
                                        int32_t target_tree, int signal_number,
                                        int32_t *raw_error) {
    if (target_tree) {
        if (group == 0 || group > (uint64_t)INT32_MAX) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (kill(-(pid_t)group, signal_number) != 0) {
            int error = errno;
            if (error == ESRCH) {
                seal_unix_note_error(raw_error, 0);
                return 0;
            }
            return seal_unix_errno_status(error, raw_error);
        }
        return 0;
    }
    if (process == 0 || process > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (kill((pid_t)process, signal_number) != 0) {
        return seal_unix_errno_status(errno, raw_error);
    }
    return 0;
}

int32_t seal_proc_platform_terminate(uint64_t process, uint64_t group,
                                     int32_t target_tree,
                                     int32_t *raw_error) {
    return seal_unix_signal_process(process, group, target_tree, SIGTERM,
                                    raw_error);
}

int32_t seal_proc_platform_kill(uint64_t process, uint64_t group,
                                int32_t target_tree, int32_t *raw_error) {
    return seal_unix_signal_process(process, group, target_tree, SIGKILL,
                                    raw_error);
}

int32_t seal_proc_platform_send_signal(uint64_t process, int32_t signal,
                                       int32_t *raw_error) {
    if (signal <= 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
#if defined(NSIG)
    if (signal >= NSIG) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
#endif
    if (process == 0 || process > (uint64_t)INT32_MAX) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (kill((pid_t)process, signal) != 0) {
        return seal_unix_errno_status(errno, raw_error);
    }
    return 0;
}

int32_t seal_proc_platform_detach(uint64_t process, uint64_t group,
                                  int32_t *raw_error) {
    (void)process;
    (void)group;
    (void)raw_error;
    return 0;
}

int32_t seal_proc_platform_release(uint64_t process, uint64_t group,
                                   int32_t detach, int32_t *raw_error) {
    (void)process;
    (void)group;
    (void)detach;
    (void)raw_error;
    return 0;
}

int32_t seal_proc_platform_input_start(uint64_t pipe, const uint8_t *data,
                                       size_t length, uint64_t *out_pump,
                                       int32_t *raw_error) {
    (void)pipe;
    (void)data;
    (void)length;
    (void)out_pump;
    seal_unix_note_error(raw_error, 0);
    return SEAL_PROC_KIND_UNSUPPORTED;
}

int32_t seal_proc_platform_input_poll(uint64_t pump, int32_t *out_state,
                                      size_t *out_written,
                                      int32_t *raw_error) {
    (void)pump;
    (void)out_state;
    (void)out_written;
    seal_unix_note_error(raw_error, 0);
    return SEAL_PROC_KIND_UNSUPPORTED;
}

int32_t seal_proc_platform_input_finish(uint64_t pump, int32_t cancel,
                                        int32_t *out_state,
                                        size_t *out_written,
                                        int32_t *raw_error) {
    (void)pump;
    (void)cancel;
    (void)out_state;
    (void)out_written;
    seal_unix_note_error(raw_error, 0);
    return SEAL_PROC_KIND_UNSUPPORTED;
}
