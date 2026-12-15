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
 * Records the process arguments. The generated C entry calls this once, before
 * any Seal code runs. `argc` and `argv` must be the values the system passed
 * to `main`; Windows ignores them and reads the wide command line instead, so
 * every argument keeps its exact text. The recorded array stays valid for the
 * whole process, as the C runtime guarantees for the arguments of `main`.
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
