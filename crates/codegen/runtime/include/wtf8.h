/*
 * Shared WTF-8 conversion helpers for the Seal runtime.
 *
 * The helpers convert between canonical WTF-8 bytes and UTF-16/WTF-16 code
 * units without replacing unpaired surrogates. They are internal to the
 * runtime archive; they are not part of the language ABI.
 *
 * `seal_wide_to_wtf8` and `seal_wtf8_to_wide` reject NUL code points because
 * paths, arguments, and environment entries are NUL-terminated at the
 * operating-system boundary. With `output == NULL` both functions measure only
 * and store the required count in `out_length`/`out_count`.
 */

#ifndef SEAL_WTF8_H
#define SEAL_WTF8_H

#include "seal_rt.h"

/* Decodes one WTF-8 sequence. Returns 0 on success and -1 on malformed input. */
int seal_wtf8_decode(const uint8_t *text, size_t length, size_t *consumed,
                     uint32_t *code_point);

/* Encodes one code point into WTF-8. Returns the width or 0 on invalid input. */
size_t seal_wtf8_encode(uint32_t value, uint8_t *output);

/* Converts UTF-16/WTF-16 code units to WTF-8. */
int32_t seal_wide_to_wtf8(const wchar_t *wide, size_t count,
                          uint8_t *output, size_t capacity,
                          size_t *out_length);

/* Converts WTF-8 bytes to UTF-16/WTF-16 code units. */
int32_t seal_wtf8_to_wide(const uint8_t *text, size_t length,
                          wchar_t *output, size_t capacity,
                          size_t *out_count);

#endif /* SEAL_WTF8_H */
