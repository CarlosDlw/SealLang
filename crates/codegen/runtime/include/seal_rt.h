/*
 * Seal runtime ABI: process primitives shared by generated programs and the
 * native runtime implementation.
 *
 * This header is internal to the compiler and its runtime. It is not a
 * language-level API and must not be exposed to Seal source.
 *
 * The ABI uses separate data/length pairs for strings: the compiler represents
 * `*str` as a fat pointer, but passing two scalars keeps the boundary free of
 * struct-by-value layout questions between LLVM and the C compiler.
 */

#ifndef SEAL_RT_H
#define SEAL_RT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32)
#define SEAL_NORETURN __declspec(noreturn)
#define SEAL_EXPORT
#else
#define SEAL_NORETURN _Noreturn
#define SEAL_EXPORT __attribute__((visibility("default")))
#endif

/*
 * Writes exactly `length` bytes to `fd`, retrying interrupted calls and
 * continuing after partial writes. Returns 0 on success and -1 when the output
 * cannot be completed.
 */
SEAL_EXPORT int seal_write(int fd, const uint8_t *data, size_t length);

/* Writes to standard output. */
SEAL_EXPORT int seal_print(const uint8_t *data, size_t length);

/* Writes to standard error. */
SEAL_EXPORT int seal_eprint(const uint8_t *data, size_t length);

/*
 * Reports an unrecoverable runtime error and terminates the process with the
 * conventional panic status (101). The function never returns, never unwinds,
 * and never allocates.
 */
SEAL_NORETURN SEAL_EXPORT void seal_panic(const uint8_t *message,
                                          size_t message_length,
                                          const uint8_t *file,
                                          size_t file_length,
                                          int32_t line,
                                          int32_t column);

/*
 * Terminates the process with `code`. The function never returns and never
 * unwinds. Destructors and cleanup that must run before exiting are the
 * program's responsibility.
 */
SEAL_NORETURN SEAL_EXPORT void seal_exit(int32_t code);

/*
 * Reads a clock. `clock` is 0 for the wall clock (UNIX time) and 1 for the
 * monotonic clock. On success the function stores the whole seconds in
 * `seconds` and the nanoseconds below one second in `nanos`, and returns 0.
 * Any other selector, a NULL out-parameter, or a failing system call returns -1
 * and leaves the out-parameters unchanged.
 */
SEAL_EXPORT int seal_clock_now(int32_t clock, int64_t *seconds, int32_t *nanos);

/*
 * Records the process arguments and initializes runtime process state. The
 * generated C entry calls this once, before any Seal code runs. `argc` and
 * `argv` must be the values the system passed to `main`; Windows ignores them
 * and reads the wide command line instead, so every argument keeps its exact
 * text. The recorded array stays valid for the whole process, as the C runtime
 * guarantees for the arguments of `main`. On POSIX this also ignores SIGPIPE
 * so a broken output or child pipe returns EPIPE instead of terminating the
 * program; spawned children restore the default SIGPIPE disposition before
 * exec.
 */
SEAL_EXPORT void seal_args_init(int32_t argc, char **argv);

/*
 * Copies the process arguments, including the program path at index zero.
 *
 * The block holds each argument followed by one zero byte, in order. When the
 * block fits in `capacity`, the function copies it, stores its size in
 * `length`, and returns 0. When it does not fit, nothing is copied, `length`
 * receives the required size, and the function returns 1. A NULL `length`
 * returns -1 and writes nothing; an argument block that cannot be read at all
 * also returns -1.
 */
SEAL_EXPORT int32_t seal_args_block(uint8_t *buffer, size_t capacity,
                                    size_t *length);

/*
 * Copies the value of environment variable `name` into `buffer`.
 *
 * `name` is a byte string and is not NUL-terminated; an empty name and a name
 * that contains a zero byte never name a variable. Returns 0 after copying the
 * value and storing its size in `length`; returns 1 when no entry has that
 * name (and stores 0 in `length`); returns 2 when the value does not fit in
 * `capacity` (nothing is copied and `length` receives the required size);
 * returns -1 for a NULL `length` or an unreadable environment. An empty value
 * is a valid value of size 0, so an empty buffer with a zero capacity reports
 * the exact size of every non-empty value in one call.
 */
SEAL_EXPORT int32_t seal_env_get(const uint8_t *name, size_t name_length,
                                 uint8_t *buffer, size_t capacity,
                                 size_t *length);

/*
 * Copies every environment entry as `name=value` followed by one zero byte.
 *
 * Entries without a name part (`=name=value`, the per-drive current
 * directories on Windows) and entries without `=` are skipped. The status
 * codes match `seal_args_block`: 0 copied, 1 too small with the required size
 * stored in `length`, and -1 for a NULL `length` or an unreadable environment.
 */
SEAL_EXPORT int32_t seal_env_block(uint8_t *buffer, size_t capacity,
                                   size_t *length);

/*
 * Sets environment variable `name` to `value` in the current process.
 *
 * Returns 0 on success, 1 when the name is empty or contains `=` or a zero
 * byte, 2 when the value contains a zero byte, and 3 when the operating system
 * refuses the change or the temporary copy cannot be allocated. The value is
 * copied, so the caller keeps its buffer.
 */
SEAL_EXPORT int32_t seal_env_set(const uint8_t *name, size_t name_length,
                                 const uint8_t *value, size_t value_length);

/*
 * Removes environment variable `name`.
 *
 * Returns 0 when an entry was removed, 1 when no entry had that name, 2 when
 * the name is empty or contains `=` or a zero byte, and 3 when the operating
 * system refuses the change or the temporary copy cannot be allocated.
 */
SEAL_EXPORT int32_t seal_env_remove(const uint8_t *name, size_t name_length);

/*
 * Filesystem runtime ABI, version 1.
 *
 * Paths are passed as native path bytes plus a length. On Unix the bytes are
 * the exact bytes the system accepts. On Windows the bytes are WTF-8: UTF-8
 * extended to encode UTF-16 code units, including unpaired surrogates,
 * losslessly. The runtime converts WTF-8 to UTF-16 at the boundary. A zero byte
 * inside a path is rejected with SEAL_FS_KIND_INVALID_INPUT before a system
 * call.
 *
 * Every function returns an int32_t status:
 *   0   success
 *  -1   the caller buffer is too small; `out_length` holds the required size
 *  -2   end of a directory stream
 *  >0   one of the SEAL_FS_KIND_* values below
 *
 * On failure, and when `raw_error` is non-null, `*raw_error` receives the raw
 * operating-system error (errno on Unix, GetLastError on Windows). The value is
 * informational; callers branch on the stable status, not on the raw code.
 * The runtime never returns or retains a caller-owned pointer. Temporary path
 * copies and directory iteration state are released by the runtime.
 */

/* Stable error categories shared with the standard library. */
#define SEAL_FS_KIND_NOT_FOUND 1
#define SEAL_FS_KIND_PERMISSION_DENIED 2
#define SEAL_FS_KIND_ALREADY_EXISTS 3
#define SEAL_FS_KIND_INVALID_INPUT 4
#define SEAL_FS_KIND_INVALID_DATA 5
#define SEAL_FS_KIND_INTERRUPTED 6
#define SEAL_FS_KIND_UNEXPECTED_EOF 7
#define SEAL_FS_KIND_WOULD_BLOCK 8
#define SEAL_FS_KIND_WRITE_ZERO 9
#define SEAL_FS_KIND_DIRECTORY_NOT_EMPTY 10
#define SEAL_FS_KIND_IS_DIRECTORY 11
#define SEAL_FS_KIND_NOT_DIRECTORY 12
#define SEAL_FS_KIND_CROSSES_DEVICES 13
#define SEAL_FS_KIND_READ_ONLY 14
#define SEAL_FS_KIND_STORAGE_FULL 15
#define SEAL_FS_KIND_FILE_TOO_LARGE 16
#define SEAL_FS_KIND_UNSUPPORTED 17
#define SEAL_FS_KIND_OTHER 18

/* File-open option bits shared with the standard library. */
#define SEAL_FS_OPEN_READ 1u
#define SEAL_FS_OPEN_WRITE 2u
#define SEAL_FS_OPEN_APPEND 4u
#define SEAL_FS_OPEN_TRUNCATE 8u
#define SEAL_FS_OPEN_CREATE 16u
#define SEAL_FS_OPEN_CREATE_NEW 32u

/* Seek origins shared with the standard library. */
#define SEAL_FS_SEEK_START 0
#define SEAL_FS_SEEK_CURRENT 1
#define SEAL_FS_SEEK_END 2

/* File kinds reported by stat and directory iteration. */
#define SEAL_FS_TYPE_UNKNOWN 0
#define SEAL_FS_TYPE_FILE 1
#define SEAL_FS_TYPE_DIRECTORY 2
#define SEAL_FS_TYPE_SYMLINK 3
#define SEAL_FS_TYPE_OTHER 4

/*
 * Portable metadata layout shared by stat and file_stat. The fields are in
 * fixed order with explicit padding so the C layout and the Seal extern struct
 * agree on every supported target.
 */
typedef struct SealFsStat {
    uint64_t size;
    int64_t modified_seconds;
    uint32_t modified_nanos;
    uint32_t mode;
    int32_t kind;
    int32_t readonly;
    int32_t has_modified;
    int32_t reserved;
} SealFsStat;

SEAL_EXPORT int32_t seal_fs_v1_open(const uint8_t *path, size_t path_length,
                                    uint32_t options, uint64_t *handle,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_close_file(uint64_t handle,
                                          int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_dup(uint64_t handle, uint64_t *duplicate,
                                   int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_read(uint64_t handle, uint8_t *buffer,
                                    size_t capacity, size_t *out_length,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_write(uint64_t handle, const uint8_t *buffer,
                                     size_t length, size_t *written,
                                     int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_seek(uint64_t handle, int64_t offset,
                                    int32_t whence, uint64_t *position,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_sync(uint64_t handle, int32_t data_only,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_set_len(uint64_t handle, uint64_t length,
                                       int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_file_stat(uint64_t handle, SealFsStat *stat,
                                         int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_stat(const uint8_t *path, size_t path_length,
                                    int32_t follow, SealFsStat *stat,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_read_dir_open(const uint8_t *path,
                                             size_t path_length,
                                             uint64_t *iterator,
                                             int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_read_dir_next(uint64_t iterator,
                                             uint8_t *buffer,
                                             size_t capacity,
                                             size_t *out_length,
                                             int32_t *kind,
                                             int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_read_dir_close(uint64_t iterator,
                                              int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_mkdir(const uint8_t *path,
                                     size_t path_length, int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_rmdir(const uint8_t *path,
                                     size_t path_length, int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_remove_file(const uint8_t *path,
                                           size_t path_length,
                                           int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_rename(const uint8_t *old_path,
                                      size_t old_length,
                                      const uint8_t *new_path,
                                      size_t new_length, int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_copy(const uint8_t *source,
                                    size_t source_length,
                                    const uint8_t *destination,
                                    size_t destination_length,
                                    int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_hard_link(const uint8_t *target,
                                         size_t target_length,
                                         const uint8_t *link,
                                         size_t link_length,
                                         int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_symlink(const uint8_t *target,
                                       size_t target_length,
                                       const uint8_t *link,
                                       size_t link_length,
                                       int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_read_link(const uint8_t *path,
                                         size_t path_length, uint8_t *buffer,
                                         size_t capacity, size_t *out_length,
                                         int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_canonicalize(const uint8_t *path,
                                            size_t path_length,
                                            uint8_t *buffer, size_t capacity,
                                            size_t *out_length,
                                            int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_set_permissions(const uint8_t *path,
                                               size_t path_length,
                                               int32_t readonly,
                                               int32_t *raw_error);
SEAL_EXPORT int32_t seal_fs_v1_chmod(const uint8_t *path, size_t path_length,
                                     uint32_t mode, int32_t *raw_error);

/*
 * Process runtime ABI, version 1.
 *
 * Handles are opaque u64 values. Pipe handles use the same operating-system
 * descriptor/handle representation as the filesystem ABI, so seal_fs_v1_read,
 * seal_fs_v1_write, and seal_fs_v1_close_file work on them. Process and job
 * handles are released only by seal_proc_v1_release.
 *
 * SEAL_PROC_NO_HANDLE marks an absent pipe handle because descriptor zero is a
 * valid handle. Process identifiers are u32 values.
 *
 * Text encoding: on POSIX every byte string is passed exactly as stored, with
 * no encoding validation. On Windows every byte string is canonical WTF-8 and
 * is converted losslessly to UTF-16, preserving unpaired surrogates. A zero
 * byte below the supplied length is rejected with
 * SEAL_PROC_KIND_INVALID_INPUT before any system call.
 *
 * Status codes use the same numbering as ErrorKind and the filesystem ABI:
 *   0   success (or the documented timeout status for wait/ready)
 *   1..18  SEAL_PROC_KIND_* error categories
 *   19  SEAL_PROC_KIND_OUT_OF_MEMORY
 * On failure, and when `raw_error` is non-null, `*raw_error` receives the raw
 * operating-system error when one exists (errno on POSIX, GetLastError on
 * Windows); it is zero for validation and allocation failures, except that a
 * Windows command line beyond the platform limit reports INVALID_INPUT with
 * raw_error set to ERROR_FILENAME_EXCED_RANGE (206). Callers branch on the
 * stable status, not on the raw code.
 */

#define SEAL_PROC_KIND_NOT_FOUND 1
#define SEAL_PROC_KIND_PERMISSION_DENIED 2
#define SEAL_PROC_KIND_ALREADY_EXISTS 3
#define SEAL_PROC_KIND_INVALID_INPUT 4
#define SEAL_PROC_KIND_INVALID_DATA 5
#define SEAL_PROC_KIND_INTERRUPTED 6
#define SEAL_PROC_KIND_UNEXPECTED_EOF 7
#define SEAL_PROC_KIND_WOULD_BLOCK 8
#define SEAL_PROC_KIND_WRITE_ZERO 9
#define SEAL_PROC_KIND_DIRECTORY_NOT_EMPTY 10
#define SEAL_PROC_KIND_IS_DIRECTORY 11
#define SEAL_PROC_KIND_NOT_DIRECTORY 12
#define SEAL_PROC_KIND_CROSSES_DEVICES 13
#define SEAL_PROC_KIND_READ_ONLY 14
#define SEAL_PROC_KIND_STORAGE_FULL 15
#define SEAL_PROC_KIND_FILE_TOO_LARGE 16
#define SEAL_PROC_KIND_UNSUPPORTED 17
#define SEAL_PROC_KIND_OTHER 18
#define SEAL_PROC_KIND_OUT_OF_MEMORY 19

/* Absent pipe handle sentinel (UINT64_MAX). */
#define SEAL_PROC_NO_HANDLE UINT64_MAX

/* Standard-stream configuration codes. */
#define SEAL_PROC_STDIO_INHERIT 0u
#define SEAL_PROC_STDIO_NULL 1u
#define SEAL_PROC_STDIO_PIPE 2u
#define SEAL_PROC_STDIO_FILE 3u

/* Environment operation codes for the encoded environment block. */
#define SEAL_PROC_ENV_SET 1u
#define SEAL_PROC_ENV_REMOVE 2u

/* Event bits reported by seal_proc_v1_ready. */
#define SEAL_PROC_EVENT_EXITED 1u
#define SEAL_PROC_EVENT_STDIN_WRITABLE 2u
#define SEAL_PROC_EVENT_STDOUT_READABLE 4u
#define SEAL_PROC_EVENT_STDERR_READABLE 8u

/* Completion states reported by the stdin pump ABI. */
#define SEAL_PROC_INPUT_STATE_DONE 0
#define SEAL_PROC_INPUT_STATE_BROKEN_PIPE 1
#define SEAL_PROC_INPUT_STATE_CANCELLED 2
#define SEAL_PROC_INPUT_STATE_ERROR 3
#define SEAL_PROC_INPUT_STATE_RUNNING 4

/* Normalized wait-state value stored in SealProcWait::state. */
#define SEAL_PROC_WAIT_STATE_NONE 0
#define SEAL_PROC_WAIT_STATE_EXITED 1

/*
 * Exact spawn input encoding.
 *
 * `program` is the exact program bytes/units, must be non-empty, and must not
 * contain NUL. The runtime never invokes a shell. A program containing a path
 * separator is executed directly; a bare name is resolved against the child's
 * effective PATH (with PATHEXT on Windows). On POSIX argv[0] is the exact
 * program bytes; on Windows the command line starts with the quoted program
 * text and then each argument.
 *
 * `arguments` is a NUL-separated block with `argument_count` entries. Each
 * entry is arbitrary non-NUL bytes terminated by one NUL byte; an empty
 * argument is an immediate NUL byte. The count is the exact number of entries
 * and the block must end immediately after the last terminator. When
 * `argument_count` is zero, `arguments_length` must be zero and the pointer is
 * ignored. The block does not include argv[0].
 *
 * The environment starts from the parent environment when `env_inherit` is 1
 * and from an empty environment when it is 0. `environment` is an ordered
 * block of `environment_count` operations. Each operation starts with a
 * 12-byte little-endian header:
 *   u32 op           SEAL_PROC_ENV_SET (1) or SEAL_PROC_ENV_REMOVE (2)
 *   u32 name_length
 *   u32 value_length
 * followed by `name_length` name bytes and `value_length` value bytes. A set
 * operation requires a non-empty name without '=' and without NUL, and a
 * value without NUL. A remove operation requires `value_length == 0` and the
 * same name rules. Operations apply in order: set replaces an existing entry,
 * remove removes all matching entries, and a later operation overrides an
 * earlier one. POSIX names are byte-exact; Windows names compare
 * case-insensitively according to Windows environment rules. Hidden Windows
 * drive-current-directory entries are preserved while inheriting and cannot
 * be named by an operation. When `environment_count` is zero,
 * `environment_length` must be zero and the pointer is ignored.
 *
 * `cwd` is the child working directory when `has_cwd` is 1. Relative working
 * directories are resolved by the platform before the child program runs;
 * relative program paths and relative PATH entries resolve against the child's
 * working directory. When `has_cwd` is 0, `cwd_length` must be zero and the
 * pointer is ignored. An empty working directory is passed to the platform and
 * fails with the platform's working-directory error rather than being
 * replaced.
 *
 * `stdin_mode`, `stdout_mode`, and `stderr_mode` are one of the
 * SEAL_PROC_STDIO_* codes. A FILE stream requires the matching `*_file` handle
 * to be a valid filesystem handle; the runtime duplicates it for the child and
 * never closes the caller's handle. For INHERIT, NULL, and PIPE streams the
 * matching `*_file` field must be SEAL_PROC_NO_HANDLE. `flags` is reserved and
 * must be zero.
 */
typedef struct SealProcSpawnSpec {
    const uint8_t *program;
    size_t program_length;
    const uint8_t *arguments;
    size_t arguments_length;
    const uint8_t *environment;
    size_t environment_length;
    const uint8_t *cwd;
    size_t cwd_length;
    uint64_t stdin_file;
    uint64_t stdout_file;
    uint64_t stderr_file;
    uint32_t argument_count;
    uint32_t environment_count;
    uint32_t env_inherit;
    uint32_t has_cwd;
    uint32_t stdin_mode;
    uint32_t stdout_mode;
    uint32_t stderr_mode;
    uint32_t flags;
} SealProcSpawnSpec;

/*
 * Result of a successful spawn. `process` is the POSIX pid or the Windows
 * process HANDLE. `control` is zero on POSIX or the Windows Job Object HANDLE.
 * `pid` is the process identifier. A pipe handle is SEAL_PROC_NO_HANDLE when
 * that stream was not configured as PIPE; when present it is owned by the
 * caller and is closed with the filesystem ABI. seal_proc_v1_release does not
 * close pipe handles. On failure every field is zero except pipe handles,
 * which are SEAL_PROC_NO_HANDLE.
 */
typedef struct SealProcSpawned {
    uint64_t process;
    uint64_t control;
    uint64_t stdin_handle;
    uint64_t stdout_handle;
    uint64_t stderr_handle;
    uint32_t pid;
    uint32_t reserved;
} SealProcSpawned;

/*
 * Normalized wait result. `state` is SEAL_PROC_WAIT_STATE_EXITED when a child
 * exited; `has_exit_code` is 1 for a normal exit and `has_signal` is 1 for a
 * signal termination on POSIX. `core_dumped` is 1 only when the platform
 * reports a core dump. On Windows `has_signal` and `core_dumped` are always
 * zero. All fields are zero when wait times out. `reserved0` and `reserved1`
 * are always zero.
 */
typedef struct SealProcWait {
    int32_t state;
    int32_t has_exit_code;
    int32_t has_signal;
    int32_t core_dumped;
    uint32_t exit_code;
    uint32_t signal;
    uint32_t reserved0;
    uint32_t reserved1;
} SealProcWait;

/*
 * Spawns a child from `spec`. On success fills `out`, transfers the parent
 * pipe handles to the caller, and returns 0. On failure leaves no child, pipe,
 * job, or temporary handle open, fills `out` with the empty result described
 * above, and returns a stable status plus the raw OS error when available.
 * Spawn setup and exec failures on POSIX are reported through an error pipe
 * and the failed child is reaped before returning; a failed exec is never
 * reported as exit code 127.
 */
SEAL_EXPORT int32_t seal_proc_v1_spawn(const SealProcSpawnSpec *spec,
                                       SealProcSpawned *out,
                                       int32_t *raw_error);

/*
 * Waits for `process` to exit up to a monotonic deadline. A negative
 * `timeout_seconds` waits without a deadline and requires
 * `timeout_nanos == 0`; otherwise `timeout_seconds >= 0` and `timeout_nanos`
 * is in 0..999999999. Returns 0 after observing and consuming the child's OS
 * wait status exactly once (out_wait is filled), returns 1 when the deadline
 * expired without consuming the status (out_wait is zero), and returns a
 * stable error status otherwise. Interrupted waits are retried with the
 * remaining monotonic deadline.
 */
SEAL_EXPORT int32_t seal_proc_v1_wait(uint64_t process,
                                      int64_t timeout_seconds,
                                      int32_t timeout_nanos,
                                      SealProcWait *out_wait,
                                      int32_t *raw_error);

/*
 * Polls a child and its pipe handles for readiness up to a monotonic deadline.
 * The timeout encoding matches seal_proc_v1_wait. Absent pipe handles are
 * passed as SEAL_PROC_NO_HANDLE and ignored. A zero `process` watches only the
 * registered pipes and never reports EXITED; this lets a caller drain pipes
 * after the direct child was already reaped. A nonzero `process` must be the
 * handle returned by spawn. `*out_events` receives a mask of
 * SEAL_PROC_EVENT_* bits. Returns 0 when at least one event bit is set, 1 when
 * the deadline expired with no events, and a stable error status otherwise.
 * Exit observation is non-reaping: the caller later calls seal_proc_v1_wait to
 * consume the status. POSIX reports stdin writable readiness when `want_write`
 * is nonzero; Windows never reports STDIN_WRITABLE and uses the input pump ABI
 * below for non-blocking stdin feeding. A zero timeout performs one immediate
 * observation.
 */
SEAL_EXPORT int32_t seal_proc_v1_ready(uint64_t process,
                                       uint64_t stdin_handle,
                                       uint64_t stdout_handle,
                                       uint64_t stderr_handle,
                                       uint32_t want_write,
                                       int64_t timeout_seconds,
                                       int32_t timeout_nanos,
                                       uint32_t *out_events,
                                       int32_t *raw_error);

/*
 * Sends SIGTERM to the child or its process group/job. When `target_tree` is
 * zero the direct child is targeted and `group` is ignored. When `target_tree`
 * is nonzero, `group` must be the POSIX process-group id or Windows Job Object
 * handle returned by spawn; POSIX uses kill(-group, SIGTERM) and Windows uses
 * TerminateJobObject(job, 1), reporting success when the group/job has no
 * remaining members. Windows direct termination uses TerminateProcess(proc,
 * 1). A direct child that already exited is handled by the caller's cached
 * status check; an ESRCH race on a direct signal is returned as NOT_FOUND.
 */
SEAL_EXPORT int32_t seal_proc_v1_terminate(uint64_t process, uint64_t group,
                                           int32_t target_tree,
                                           int32_t *raw_error);

/* Same contract as terminate, using SIGKILL or TerminateProcess. */
SEAL_EXPORT int32_t seal_proc_v1_kill(uint64_t process, uint64_t group,
                                      int32_t target_tree,
                                      int32_t *raw_error);

/*
 * Sends signal number `signal` to the direct POSIX child. Invalid signal
 * numbers return INVALID_INPUT. Windows has no portable direct signal model
 * and always returns SEAL_PROC_KIND_UNSUPPORTED with raw_error set to
 * ERROR_CALL_NOT_IMPLEMENTED.
 */
SEAL_EXPORT int32_t seal_proc_v1_send_signal(uint64_t process, int32_t signal,
                                             int32_t *raw_error);

/*
 * Clears the Windows job's kill-on-close policy while retaining every handle,
 * so a later release does not terminate the child or its descendants. On
 * POSIX this is a no-op and returns 0. On failure no policy or handle changes
 * and the caller still owns both handles. Use this before transferring
 * ownership to a detached process handle; release then closes the handles
 * without killing the child.
 */
SEAL_EXPORT int32_t seal_proc_v1_detach(uint64_t process, uint64_t group,
                                        int32_t *raw_error);

/*
 * Releases the owned process and control handles. On POSIX this is a no-op
 * because process handles are pids and have no OS handle to close. On Windows
 * it closes the process handle and the Job Object handle. When `detach` is
 * nonzero the Windows job's kill-on-close policy is cleared before any handle
 * is closed; if clearing fails, no handle is closed and the error is returned
 * so the caller keeps ownership. On normal release closing the job applies its
 * kill-on-close policy. `detach` must be 0 or 1. Close failures are reported
 * after attempting to close each valid handle.
 */
SEAL_EXPORT int32_t seal_proc_v1_release(uint64_t process, uint64_t group,
                                         int32_t detach, int32_t *raw_error);

/*
 * Starts writing `data` to the child's stdin pipe on a background thread.
 * `pipe` must be a pipe handle returned by spawn and stays owned by the
 * caller; the caller must not close it until the pump is finished. `data` and
 * `length` must describe a non-empty buffer; the caller keeps the bytes valid
 * until seal_proc_v1_input_finish returns. On success `out_pump` receives a
 * nonzero pump identifier and the caller owns it until finish. Windows
 * implements the pump; POSIX returns SEAL_PROC_KIND_UNSUPPORTED because its
 * capture loop polls stdin writable readiness directly. Invalid input returns
 * SEAL_PROC_KIND_INVALID_INPUT with no pump created.
 */
SEAL_EXPORT int32_t seal_proc_v1_input_start(uint64_t pipe,
                                             const uint8_t *data,
                                             size_t length, uint64_t *out_pump,
                                             int32_t *raw_error);

/*
 * Observes a pump without waiting or consuming it. `*out_state` receives the
 * current SEAL_PROC_INPUT_STATE_* value and `*out_written` receives a snapshot
 * of the number of pipe bytes accepted so far. Returns 0 and leaves the pump
 * owned by the caller. POSIX returns SEAL_PROC_KIND_UNSUPPORTED.
 */
SEAL_EXPORT int32_t seal_proc_v1_input_poll(uint64_t pump, int32_t *out_state,
                                            size_t *out_written,
                                            int32_t *raw_error);

/*
 * Stops a pump, joins its thread, releases it, and returns its completion
 * state in `out_state` and the number of pipe bytes accepted in
 * `out_written`. `cancel` must be 0 or 1. When `cancel` is nonzero the pump
 * stops writing as soon as the current blocked write can be interrupted;
 * when it is zero the pump is allowed to finish writing the buffer. A child
 * that closed its stdin pipe is reported as SEAL_PROC_INPUT_STATE_BROKEN_PIPE
 * with status 0. A pump write failure other than a broken pipe returns a
 * stable error status with the raw error and sets state
 * SEAL_PROC_INPUT_STATE_ERROR. The pump identifier is consumed on every return
 * path. POSIX returns SEAL_PROC_KIND_UNSUPPORTED.
 */
SEAL_EXPORT int32_t seal_proc_v1_input_finish(uint64_t pump, int32_t cancel,
                                              int32_t *out_state,
                                              size_t *out_written,
                                              int32_t *raw_error);

/*
 * Allocates `size` bytes aligned to `align`, which must be a power of two.
 * Returns NULL for invalid alignment, layout overflow, or allocation failure.
 * A zero size returns a non-null dangling pointer equal to `align` without
 * allocating; it must never be dereferenced.
 */
SEAL_EXPORT void *seal_alloc(size_t size, size_t align);

/* Same contract as seal_alloc, with every allocated byte zeroed. */
SEAL_EXPORT void *seal_alloc_zeroed(size_t size, size_t align);

/*
 * Resizes a block returned by this ABI. `pointer == NULL` behaves like
 * seal_alloc(new_size, align); a zero `new_size` releases the block and returns
 * the dangling pointer for `align`. On success the first min(old_size,
 * new_size) bytes are preserved and a grown tail is uninitialized. Returns
 * NULL for invalid alignment, layout overflow, or allocation failure and
 * leaves the old block valid.
 *
 * `old_size` and `align` must be the layout used to create the current block.
 * A pointer returned by a zero-size allocation is not a block; use seal_alloc
 * for the first real allocation.
 */
SEAL_EXPORT void *seal_realloc(void *pointer, size_t old_size, size_t align,
                               size_t new_size);

/*
 * Releases a block returned by this ABI. `pointer == NULL` and `size == 0` are
 * no-ops. `size` and `align` must be the layout used to create the block; any
 * other layout is outside this contract.
 */
SEAL_EXPORT void seal_dealloc(void *pointer, size_t size, size_t align);

#ifdef __cplusplus
}
#endif

#endif /* SEAL_RT_H */
