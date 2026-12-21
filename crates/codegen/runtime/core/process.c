/*
 * Portable process runtime ABI dispatch for the Seal runtime, version 1.
 *
 * This translation unit validates and decodes every spawn input before any
 * operating-system call, dispatches to the platform backend, and owns no
 * persistent state. Validation and allocation failures carry raw_error zero;
 * platform failures carry the operating system's raw error code when one is
 * available.
 */

#include "seal_rt.h"
#include "process_internal.h"

#include <stdlib.h>
#include <string.h>

static void seal_proc_note_error(int32_t *raw_error, int32_t value) {
    if (raw_error != NULL) {
        *raw_error = value;
    }
}

static uint32_t seal_proc_read_u32_le(const uint8_t *bytes) {
    return (uint32_t)bytes[0] | ((uint32_t)bytes[1] << 8) |
           ((uint32_t)bytes[2] << 16) | ((uint32_t)bytes[3] << 24);
}

/* Returns 1 when `count` elements of `element_size` overflow size_t. */
static int seal_proc_array_overflows(size_t count, size_t element_size) {
#if SIZE_MAX > UINT32_MAX
    (void)count;
    (void)element_size;
    return 0;
#else
    return element_size != 0 && count > SIZE_MAX / element_size;
#endif
}

/* Returns 1 when `data` contains a zero byte in its first `length` bytes. */
static int seal_proc_contains_nul(const uint8_t *data, size_t length) {
    return length != 0 && memchr(data, 0, length) != NULL;
}

static int32_t seal_proc_validate_name(const uint8_t *name, size_t length) {
    if (length == 0 || name == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (memchr(name, '=', length) != NULL ||
        seal_proc_contains_nul(name, length)) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return 0;
}

static int32_t seal_proc_decode_arguments(const SealProcSpawnSpec *spec,
                                          SealProcSlice **out_arguments,
                                          size_t *out_count) {
    *out_arguments = NULL;
    *out_count = 0;
    if (spec->argument_count == 0) {
        if (spec->arguments_length != 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        return 0;
    }
    if (spec->arguments == NULL || spec->arguments_length == 0 ||
        (size_t)spec->argument_count > spec->arguments_length ||
        seal_proc_array_overflows((size_t)spec->argument_count,
                                  sizeof(SealProcSlice))) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealProcSlice *arguments =
        (SealProcSlice *)malloc((size_t)spec->argument_count *
                                sizeof(SealProcSlice));
    if (arguments == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    size_t offset = 0;
    for (size_t index = 0; index < (size_t)spec->argument_count; index++) {
        size_t start = offset;
        while (offset < spec->arguments_length &&
               spec->arguments[offset] != 0) {
            offset++;
        }
        if (offset == spec->arguments_length) {
            free(arguments);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        arguments[index].data = spec->arguments + start;
        arguments[index].length = offset - start;
        offset++;
    }
    if (offset != spec->arguments_length) {
        free(arguments);
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_arguments = arguments;
    *out_count = (size_t)spec->argument_count;
    return 0;
}

static int32_t seal_proc_decode_environment(const SealProcSpawnSpec *spec,
                                            SealProcEnvOp **out_environment,
                                            size_t *out_count) {
    *out_environment = NULL;
    *out_count = 0;
    if (spec->environment_count == 0) {
        if (spec->environment_length != 0) {
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        return 0;
    }
    if (spec->environment == NULL || spec->environment_length < 12 ||
        (size_t)spec->environment_count >
            spec->environment_length / 12 ||
        seal_proc_array_overflows((size_t)spec->environment_count,
                                  sizeof(SealProcEnvOp))) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealProcEnvOp *operations =
        (SealProcEnvOp *)malloc((size_t)spec->environment_count *
                                sizeof(SealProcEnvOp));
    if (operations == NULL) {
        return SEAL_PROC_KIND_OUT_OF_MEMORY;
    }
    size_t offset = 0;
    for (size_t index = 0; index < (size_t)spec->environment_count; index++) {
        if (spec->environment_length - offset < 12) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        const uint8_t *header = spec->environment + offset;
        offset += 12;
        uint32_t op = seal_proc_read_u32_le(header);
        uint32_t name_length = seal_proc_read_u32_le(header + 4);
        uint32_t value_length = seal_proc_read_u32_le(header + 8);
        size_t remaining = spec->environment_length - offset;
        if ((size_t)name_length > remaining) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        remaining -= (size_t)name_length;
        if ((size_t)value_length > remaining) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        const uint8_t *name = spec->environment + offset;
        offset += (size_t)name_length;
        const uint8_t *value = spec->environment + offset;
        offset += (size_t)value_length;
        if (op != SEAL_PROC_ENV_SET && op != SEAL_PROC_ENV_REMOVE) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (seal_proc_validate_name(name, (size_t)name_length) != 0) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (seal_proc_contains_nul(value, (size_t)value_length)) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        if (op == SEAL_PROC_ENV_REMOVE && value_length != 0) {
            free(operations);
            return SEAL_PROC_KIND_INVALID_INPUT;
        }
        operations[index].op = op;
        operations[index].name.data = name;
        operations[index].name.length = (size_t)name_length;
        operations[index].value.data = value;
        operations[index].value.length = (size_t)value_length;
    }
    if (offset != spec->environment_length) {
        free(operations);
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_environment = operations;
    *out_count = (size_t)spec->environment_count;
    return 0;
}

static int32_t seal_proc_validate_spawn(const SealProcSpawnSpec *spec,
                                        SealProcRequest *request) {
    memset(request, 0, sizeof(*request));
    if (spec->program == NULL || spec->program_length == 0 ||
        seal_proc_contains_nul(spec->program, spec->program_length)) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    request->program = spec->program;
    request->program_length = spec->program_length;

    int32_t status =
        seal_proc_decode_arguments(spec, &request->arguments,
                                   &request->argument_count);
    if (status != 0) {
        return status;
    }
    if (spec->env_inherit != 0 && spec->env_inherit != 1) {
        free(request->arguments);
        request->arguments = NULL;
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    request->env_inherit = spec->env_inherit;
    status = seal_proc_decode_environment(spec, &request->environment,
                                          &request->environment_count);
    if (status != 0) {
        free(request->arguments);
        request->arguments = NULL;
        return status;
    }
    if (spec->has_cwd != 0 && spec->has_cwd != 1) {
        goto invalid;
    }
    if (spec->has_cwd == 0) {
        if (spec->cwd_length != 0) {
            goto invalid;
        }
    } else {
        if (spec->cwd == NULL && spec->cwd_length != 0) {
            goto invalid;
        }
        if (seal_proc_contains_nul(spec->cwd, spec->cwd_length)) {
            goto invalid;
        }
    }
    request->cwd = spec->cwd;
    request->cwd_length = spec->cwd_length;
    request->has_cwd = (int)spec->has_cwd;
    if (spec->flags != 0) {
        goto invalid;
    }

    const uint32_t modes[3] = {spec->stdin_mode, spec->stdout_mode,
                               spec->stderr_mode};
    const uint64_t files[3] = {spec->stdin_file, spec->stdout_file,
                               spec->stderr_file};
    for (size_t index = 0; index < 3; index++) {
        if (modes[index] > SEAL_PROC_STDIO_FILE) {
            goto invalid;
        }
        if (modes[index] == SEAL_PROC_STDIO_FILE) {
            if (files[index] == SEAL_PROC_NO_HANDLE) {
                goto invalid;
            }
        } else if (files[index] != SEAL_PROC_NO_HANDLE) {
            goto invalid;
        }
        request->stdio_modes[index] = modes[index];
        request->stdio_files[index] = files[index];
    }
    return 0;

invalid:
    free(request->arguments);
    free(request->environment);
    memset(request, 0, sizeof(*request));
    return SEAL_PROC_KIND_INVALID_INPUT;
}

static int seal_proc_timeout_valid(int64_t seconds, int32_t nanos) {
    if (seconds < 0) {
        return nanos == 0;
    }
    return nanos >= 0 && nanos < 1000000000;
}

static void seal_proc_empty_spawned(SealProcSpawned *out) {
    memset(out, 0, sizeof(*out));
    out->stdin_handle = SEAL_PROC_NO_HANDLE;
    out->stdout_handle = SEAL_PROC_NO_HANDLE;
    out->stderr_handle = SEAL_PROC_NO_HANDLE;
}

SEAL_EXPORT int32_t seal_proc_v1_spawn(const SealProcSpawnSpec *spec,
                                       SealProcSpawned *out,
                                       int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    seal_proc_empty_spawned(out);
    if (spec == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    SealProcRequest request;
    int32_t status = seal_proc_validate_spawn(spec, &request);
    if (status != 0) {
        return status;
    }
    status = seal_proc_platform_spawn(&request, out, raw_error);
    free(request.arguments);
    free(request.environment);
    if (status != 0) {
        seal_proc_empty_spawned(out);
    }
    return status;
}

SEAL_EXPORT int32_t seal_proc_v1_wait(uint64_t process,
                                      int64_t timeout_seconds,
                                      int32_t timeout_nanos,
                                      SealProcWait *out_wait,
                                      int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out_wait == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    memset(out_wait, 0, sizeof(*out_wait));
    if (!seal_proc_timeout_valid(timeout_seconds, timeout_nanos)) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_wait(process, timeout_seconds, timeout_nanos,
                                   out_wait, raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_ready(uint64_t process,
                                       uint64_t stdin_handle,
                                       uint64_t stdout_handle,
                                       uint64_t stderr_handle,
                                       uint32_t want_write,
                                       int64_t timeout_seconds,
                                       int32_t timeout_nanos,
                                       uint32_t *out_events,
                                       int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out_events == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_events = 0;
    if (!seal_proc_timeout_valid(timeout_seconds, timeout_nanos)) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_ready(process, stdin_handle, stdout_handle,
                                    stderr_handle, want_write,
                                    timeout_seconds, timeout_nanos, out_events,
                                    raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_terminate(uint64_t process, uint64_t group,
                                           int32_t target_tree,
                                           int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    return seal_proc_platform_terminate(process, group, target_tree != 0 ? 1 : 0,
                                        raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_kill(uint64_t process, uint64_t group,
                                      int32_t target_tree,
                                      int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    return seal_proc_platform_kill(process, group, target_tree != 0 ? 1 : 0,
                                   raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_send_signal(uint64_t process, int32_t signal,
                                             int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    return seal_proc_platform_send_signal(process, signal, raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_detach(uint64_t process, uint64_t group,
                                        int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    return seal_proc_platform_detach(process, group, raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_release(uint64_t process, uint64_t group,
                                         int32_t detach, int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (detach != 0 && detach != 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_release(process, group, detach, raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_input_start(uint64_t pipe,
                                             const uint8_t *data,
                                             size_t length, uint64_t *out_pump,
                                             int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out_pump == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_pump = 0;
    if (pipe == 0 || pipe == SEAL_PROC_NO_HANDLE || data == NULL ||
        length == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_input_start(pipe, data, length, out_pump,
                                          raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_input_poll(uint64_t pump, int32_t *out_state,
                                            size_t *out_written,
                                            int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out_state == NULL || out_written == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_state = SEAL_PROC_INPUT_STATE_ERROR;
    *out_written = 0;
    if (pump == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_input_poll(pump, out_state, out_written,
                                         raw_error);
}

SEAL_EXPORT int32_t seal_proc_v1_input_finish(uint64_t pump, int32_t cancel,
                                              int32_t *out_state,
                                              size_t *out_written,
                                              int32_t *raw_error) {
    seal_proc_note_error(raw_error, 0);
    if (out_state == NULL || out_written == NULL) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    *out_state = SEAL_PROC_INPUT_STATE_ERROR;
    *out_written = 0;
    if (cancel != 0 && cancel != 1) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    if (pump == 0) {
        return SEAL_PROC_KIND_INVALID_INPUT;
    }
    return seal_proc_platform_input_finish(pump, cancel, out_state,
                                           out_written, raw_error);
}
