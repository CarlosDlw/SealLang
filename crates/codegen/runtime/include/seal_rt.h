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
