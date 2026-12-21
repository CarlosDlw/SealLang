/*
 * Shared WTF-8 conversion helpers for the Seal runtime.
 *
 * The filesystem, environment, and process boundaries must agree on surrogate
 * handling, so the conversion lives in one translation unit. The helpers are
 * pure, allocate nothing, and report the same stable status numbers used by
 * the filesystem ABI.
 */

#include "wtf8.h"

/* Decodes one WTF-8 sequence. Returns 0 on success and -1 on malformed input. */
int seal_wtf8_decode(const uint8_t *text, size_t length, size_t *consumed,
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
size_t seal_wtf8_encode(uint32_t value, uint8_t *output) {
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
 * Converts UTF-16/WTF-16 code units to WTF-8. Unpaired surrogates become their
 * three-byte WTF-8 form; a paired surrogate becomes one four-byte scalar. NUL
 * is rejected because no path may contain it.
 */
int32_t seal_wide_to_wtf8(const wchar_t *wide, size_t count,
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
 */
int32_t seal_wtf8_to_wide(const uint8_t *text, size_t length,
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
