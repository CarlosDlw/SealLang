/*
 * Internal interface between the portable process dispatch layer and the
 * platform process backends. Not part of the public runtime ABI.
 */

#ifndef SEAL_PROCESS_INTERNAL_H
#define SEAL_PROCESS_INTERNAL_H

#include "seal_rt.h"

typedef struct SealProcSlice {
    const uint8_t *data;
    size_t length;
} SealProcSlice;

typedef struct SealProcEnvOp {
    uint32_t op;
    SealProcSlice name;
    SealProcSlice value;
} SealProcEnvOp;

/*
 * Validated, decoded spawn request. All slices borrow the caller's buffers and
 * stay valid for the duration of the platform spawn call. The platform backend
 * must not retain any pointer after returning.
 */
typedef struct SealProcRequest {
    const uint8_t *program;
    size_t program_length;
    SealProcSlice *arguments;
    size_t argument_count;
    uint32_t env_inherit;
    SealProcEnvOp *environment;
    size_t environment_count;
    const uint8_t *cwd;
    size_t cwd_length;
    int has_cwd;
    uint32_t stdio_modes[3];
    uint64_t stdio_files[3];
} SealProcRequest;

/* Platform backends implement these functions in process_unix.c or
 * process_windows.c. Inputs are validated by process.c before dispatch; each
 * backend also validates platform-specific handle ranges and conversions. */
int32_t seal_proc_platform_spawn(const SealProcRequest *request,
                                 SealProcSpawned *out, int32_t *raw_error);
int32_t seal_proc_platform_wait(uint64_t process, int64_t timeout_seconds,
                                int32_t timeout_nanos, SealProcWait *out_wait,
                                int32_t *raw_error);
int32_t seal_proc_platform_ready(uint64_t process, uint64_t stdin_handle,
                                 uint64_t stdout_handle,
                                 uint64_t stderr_handle, uint32_t want_write,
                                 int64_t timeout_seconds,
                                 int32_t timeout_nanos, uint32_t *out_events,
                                 int32_t *raw_error);
int32_t seal_proc_platform_terminate(uint64_t process, uint64_t group,
                                     int32_t target_tree,
                                     int32_t *raw_error);
int32_t seal_proc_platform_kill(uint64_t process, uint64_t group,
                                int32_t target_tree, int32_t *raw_error);
int32_t seal_proc_platform_send_signal(uint64_t process, int32_t signal,
                                       int32_t *raw_error);
int32_t seal_proc_platform_detach(uint64_t process, uint64_t group,
                                  int32_t *raw_error);
int32_t seal_proc_platform_release(uint64_t process, uint64_t group,
                                   int32_t detach, int32_t *raw_error);
int32_t seal_proc_platform_input_start(uint64_t pipe, const uint8_t *data,
                                       size_t length, uint64_t *out_pump,
                                       int32_t *raw_error);
int32_t seal_proc_platform_input_poll(uint64_t pump, int32_t *out_state,
                                      size_t *out_written,
                                      int32_t *raw_error);
int32_t seal_proc_platform_input_finish(uint64_t pump, int32_t cancel,
                                        int32_t *out_state,
                                        size_t *out_written,
                                        int32_t *raw_error);

#endif /* SEAL_PROCESS_INTERNAL_H */
