/*
 * Clock primitives for the Seal runtime.
 *
 * The wall clock and the monotonic clock share one function so the standard
 * library has a single ABI and every platform branch lives in this translation
 * unit. The implementation never allocates, takes no lock, and ignores the
 * locale.
 */

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
/* Strict C11 hides clock_gettime and CLOCK_MONOTONIC without this request. */
#define _POSIX_C_SOURCE 200809L
#endif

#include "seal_rt.h"

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <time.h>
#endif

/* Clock selectors shared with the standard library. */
#define SEAL_CLOCK_REALTIME 0
#define SEAL_CLOCK_MONOTONIC 1

#if defined(_WIN32)

/* One hundred-nanosecond intervals between 1601-01-01 and 1970-01-01. */
#define SEAL_EPOCH_OFFSET 116444736000000000ULL

/*
 * Reads the wall clock. `GetSystemTimePreciseAsFileTime` needs Windows 8 or
 * later; older targets fall back to the coarser `GetSystemTimeAsFileTime`.
 */
static int seal_realtime(int64_t *seconds, int32_t *nanos) {
    FILETIME file_time;
#if defined(_WIN32_WINNT) && _WIN32_WINNT >= 0x0602
    GetSystemTimePreciseAsFileTime(&file_time);
#else
    GetSystemTimeAsFileTime(&file_time);
#endif
    ULARGE_INTEGER value;
    value.LowPart = file_time.dwLowDateTime;
    value.HighPart = file_time.dwHighDateTime;
    if (value.QuadPart < SEAL_EPOCH_OFFSET) {
        return -1;
    }
    uint64_t since_epoch = value.QuadPart - SEAL_EPOCH_OFFSET;
    *seconds = (int64_t)(since_epoch / 10000000ULL);
    *nanos = (int32_t)((since_epoch % 10000000ULL) * 100ULL);
    return 0;
}

/* Reads the monotonic clock from the performance counter. */
static int seal_monotonic(int64_t *seconds, int32_t *nanos) {
    LARGE_INTEGER frequency;
    LARGE_INTEGER counter;
    if (!QueryPerformanceFrequency(&frequency) ||
        !QueryPerformanceCounter(&counter)) {
        return -1;
    }
    if (frequency.QuadPart <= 0 || counter.QuadPart < 0) {
        return -1;
    }
    uint64_t ticks = (uint64_t)counter.QuadPart;
    uint64_t rate = (uint64_t)frequency.QuadPart;
    *seconds = (int64_t)(ticks / rate);
    *nanos = (int32_t)(((ticks % rate) * 1000000000ULL) / rate);
    return 0;
}

#else

/* Reads one POSIX clock. */
static int seal_clock_read(clockid_t clock, int64_t *seconds, int32_t *nanos) {
    struct timespec value;
    if (clock_gettime(clock, &value) != 0) {
        return -1;
    }
    *seconds = (int64_t)value.tv_sec;
    *nanos = (int32_t)value.tv_nsec;
    return 0;
}

#endif

SEAL_EXPORT int seal_clock_now(int32_t clock, int64_t *seconds,
                               int32_t *nanos) {
    if (seconds == NULL || nanos == NULL) {
        return -1;
    }
    switch (clock) {
    case SEAL_CLOCK_REALTIME:
#if defined(_WIN32)
        return seal_realtime(seconds, nanos);
#else
        return seal_clock_read(CLOCK_REALTIME, seconds, nanos);
#endif
    case SEAL_CLOCK_MONOTONIC:
#if defined(_WIN32)
        return seal_monotonic(seconds, nanos);
#else
        return seal_clock_read(CLOCK_MONOTONIC, seconds, nanos);
#endif
    default:
        return -1;
    }
}
