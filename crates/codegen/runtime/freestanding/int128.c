/*
 * 128-bit integer builtins for freestanding links.
 *
 * LLVM has no 128-bit divide instruction on the targets this project supports,
 * so it lowers `udiv`, `urem`, `sdiv`, and `srem` over 128-bit integers to the
 * compiler-rt/libgcc entry points `__udivti3`, `__umodti3`, `__divti3`, and
 * `__modti3`. A freestanding link is `-nostdlib`, which excludes the library
 * that normally provides them, so the compiler ships its own: this translation
 * unit is compiled with the target's C compiler at link time, next to the
 * `exit` stub, and never depends on a C library.
 *
 * The implementations use 64-bit operations only. Written naively, with
 * `unsigned __int128 / ...`, the C compiler would lower the division back into
 * a call to the very function being defined.
 *
 * The signed forms follow the ABI contract that the divisor is never zero:
 * LLVM assumes a trapping division there and proves the same of the call.
 */

#include <stddef.h>
#include <stdint.h>

#if defined(__SIZEOF_INT128__)

#if defined(__BYTE_ORDER__) && (__BYTE_ORDER__ == __ORDER_BIG_ENDIAN__)
typedef struct {
    uint64_t high;
    uint64_t low;
} seal_halves;
#else
typedef struct {
    uint64_t low;
    uint64_t high;
} seal_halves;
#endif

__extension__ typedef unsigned __int128 seal_u128;
__extension__ typedef __int128 seal_i128;

typedef union {
    seal_u128 wide;
    seal_halves halves;
} seal_view;

/* Returns the halves of `value`, the form every operation below works on. */
static seal_halves seal_split(seal_u128 value) {
    seal_view view;
    view.wide = value;
    return view.halves;
}

/* Returns the 128-bit value `halves` spells out. */
static seal_u128 seal_join(seal_halves halves) {
    seal_view view;
    view.halves = halves;
    return view.wide;
}

/* Returns whether `left` is at least `right`, compared as 128-bit magnitudes. */
static int seal_at_least(seal_halves left, seal_halves right) {
    if (left.high != right.high) {
        return left.high > right.high;
    }
    return left.low >= right.low;
}

/* Returns `left - right` modulo 2^128. */
static seal_halves seal_difference(seal_halves left, seal_halves right) {
    seal_halves result;
    result.low = left.low - right.low;
    result.high = left.high - right.high - (left.low < right.low ? 1u : 0u);
    return result;
}

/*
 * Divides `dividend` by `divisor`, returning the quotient and storing the
 * remainder through `remainder` when it is not NULL.
 *
 * The general case is shift-subtract over the 128 dividend bits, one bit per
 * step: each step shifts the running remainder left and subtracts the divisor
 * when it no longer fits. The top bit shifted out is the 129th bit of the
 * remainder, which only exists when the divisor is above 2^127; it always
 * equals or exceeds the divisor, so it counts as a subtraction by itself.
 *
 * Values that fit in 64 bits divide directly, which is what formatting
 * unsigned integers repeats for every digit.
 */
static seal_u128 seal_divide(seal_u128 dividend, seal_u128 divisor,
                             seal_u128 *remainder) {
    seal_halves numerator = seal_split(dividend);
    seal_halves denominator = seal_split(divisor);
    seal_halves quotient = {0, 0};
    seal_halves rest = {0, 0};
    if (denominator.high == 0 && denominator.low == 0) {
        __builtin_trap();
    }
    if (numerator.high == 0 && denominator.high == 0) {
        quotient.low = numerator.low / denominator.low;
        if (remainder != NULL) {
            rest.low = numerator.low % denominator.low;
            *remainder = seal_join(rest);
        }
        return seal_join(quotient);
    }
    for (int bit = 127; bit >= 0; bit--) {
        int overflow = (int)(rest.high >> 63);
        rest.high = (rest.high << 1) | (rest.low >> 63);
        rest.low = (rest.low << 1) | ((bit >= 64)
                                          ? ((numerator.high >> (unsigned)(bit - 64)) & 1u)
                                          : ((numerator.low >> (unsigned)bit) & 1u));
        quotient.high = (quotient.high << 1) | (quotient.low >> 63);
        quotient.low <<= 1;
        if (overflow != 0 || seal_at_least(rest, denominator)) {
            rest = seal_difference(rest, denominator);
            quotient.low |= 1u;
        }
    }
    if (remainder != NULL) {
        *remainder = seal_join(rest);
    }
    return seal_join(quotient);
}

/* Returns the magnitude of `value`. */
static seal_u128 seal_magnitude(seal_i128 value) {
    seal_u128 wide = (seal_u128)value;
    return value < 0 ? (seal_u128)0 - wide : wide;
}

/* Returns the 128-bit product of `left` and `right` modulo 2^128. */
static seal_u128 seal_product(seal_u128 left, seal_u128 right) {
    seal_halves multiplicand = seal_split(left);
    seal_halves multiplier = seal_split(right);
    seal_halves product = {0, 0};
    seal_u128 low = (seal_u128)multiplicand.low * (seal_u128)multiplier.low;
    seal_halves carry = seal_split(low);
    product.low = carry.low;
    product.high = carry.high + multiplicand.high * multiplier.low +
                   multiplicand.low * multiplier.high;
    return seal_join(product);
}

/* Returns `value` shifted left by `count` bits, zero when the shift empties it. */
static seal_u128 seal_shift_left(seal_u128 value, unsigned count) {
    seal_halves halves = seal_split(value);
    seal_halves result = {0, 0};
    if (count >= 128) {
        return 0;
    }
    if (count >= 64) {
        result.high = halves.low << (count - 64);
    } else {
        result.high = (halves.high << count) | (count == 0 ? 0 : (halves.low >> (64 - count)));
        result.low = halves.low << count;
    }
    return seal_join(result);
}

/* Returns the logical right shift of `value` by `count` bits. */
static seal_u128 seal_shift_right(seal_u128 value, unsigned count) {
    seal_halves halves = seal_split(value);
    seal_halves result = {0, 0};
    if (count >= 128) {
        return 0;
    }
    if (count >= 64) {
        result.low = halves.high >> (count - 64);
    } else {
        result.low = (halves.low >> count) | (count == 0 ? 0 : (halves.high << (64 - count)));
        result.high = halves.high >> count;
    }
    return seal_join(result);
}

/* Returns the arithmetic right shift of `value` by `count` bits. */
static seal_i128 seal_shift_right_signed(seal_i128 value, unsigned count) {
    seal_halves halves = seal_split((seal_u128)value);
    seal_halves result = {0, 0};
    int negative = (int)(halves.high >> 63);
    uint64_t fill = negative ? UINT64_MAX : 0;
    if (count >= 128) {
        result.low = fill;
        result.high = fill;
        return (seal_i128)seal_join(result);
    }
    if (count >= 64) {
        result.high = fill;
        result.low = count == 64 ? halves.high
                                 : (halves.high >> (count - 64)) |
                                       (fill << (128 - count));
        return (seal_i128)seal_join(result);
    }
    if (count == 0) {
        return value;
    }
    result.high = (halves.high >> count) | (fill << (64 - count));
    result.low = (halves.low >> count) | (halves.high << (64 - count));
    return (seal_i128)seal_join(result);
}

__attribute__((visibility("default"))) seal_u128 __udivmodti4(seal_u128 dividend,
                                                             seal_u128 divisor,
                                                             seal_u128 *remainder) {
    return seal_divide(dividend, divisor, remainder);
}

__attribute__((visibility("default"))) seal_u128 __udivti3(seal_u128 dividend,
                                                           seal_u128 divisor) {
    return seal_divide(dividend, divisor, NULL);
}

__attribute__((visibility("default"))) seal_u128 __umodti3(seal_u128 dividend,
                                                           seal_u128 divisor) {
    seal_u128 remainder = 0;
    (void)seal_divide(dividend, divisor, &remainder);
    return remainder;
}

__attribute__((visibility("default"))) seal_i128 __divti3(seal_i128 dividend,
                                                          seal_i128 divisor) {
    seal_u128 quotient = seal_divide(seal_magnitude(dividend), seal_magnitude(divisor), NULL);
    int negative = (dividend < 0) != (divisor < 0);
    return negative ? (seal_i128)((seal_u128)0 - quotient) : (seal_i128)quotient;
}

__attribute__((visibility("default"))) seal_i128 __modti3(seal_i128 dividend,
                                                          seal_i128 divisor) {
    seal_u128 remainder = 0;
    (void)seal_divide(seal_magnitude(dividend), seal_magnitude(divisor), &remainder);
    return dividend < 0 ? (seal_i128)((seal_u128)0 - remainder) : (seal_i128)remainder;
}

__attribute__((visibility("default"))) seal_i128 __multi3(seal_i128 left, seal_i128 right) {
    return (seal_i128)seal_product((seal_u128)left, (seal_u128)right);
}

__attribute__((visibility("default"))) seal_i128 __negti2(seal_i128 value) {
    return (seal_i128)((seal_u128)0 - (seal_u128)value);
}

__attribute__((visibility("default"))) seal_u128 __ashlti3(seal_u128 value, int count) {
    return seal_shift_left(value, (unsigned)count);
}

__attribute__((visibility("default"))) seal_u128 __lshrti3(seal_u128 value, int count) {
    return seal_shift_right(value, (unsigned)count);
}

__attribute__((visibility("default"))) seal_i128 __ashrti3(seal_i128 value, int count) {
    return seal_shift_right_signed(value, (unsigned)count);
}

/*
 * Floating-point conversions.
 *
 * LLVM lowers a conversion between a 128-bit integer and a floating-point value
 * to a compiler-rt entry point, which a freestanding link does not have either.
 * The C conversion cannot implement it: casting an `unsigned __int128` to a
 * `double` compiles back into a call to the very function being defined. Every
 * routine below therefore works on 64-bit halves, and the scaling and the
 * truncation are exact: a power of two is subtracted or multiplied only when the
 * result is representable, so no operation rounds twice.
 *
 * The rounding is the one a conversion to a narrower precision promises: to the
 * nearest value, with a tie going to the even mantissa.
 */

/* The bit scan the conversion below rounds with, defined with the builtins. */
int __clzti2(seal_u128 value);

/* Returns whether any of the `bits` lowest bits of `value` is set. */
static int seal_below(seal_u128 value, unsigned bits) {
    seal_halves halves = seal_split(value);
    if (bits == 0) {
        return 0;
    }
    if (bits < 64) {
        return (halves.low & ((1ull << bits) - 1ull)) != 0;
    }
    if (bits == 64) {
        return halves.low != 0;
    }
    if (halves.low != 0) {
        return 1;
    }
    if (bits < 128) {
        return (halves.high & ((1ull << (bits - 64)) - 1ull)) != 0;
    }
    return value != 0;
}

/* Returns `value` scaled by `2^shift`, without a library call. */
static double seal_scale(double value, int shift) {
    double factor = 1.0;
    double power = 2.0;
    while (shift > 0) {
        if ((shift & 1) != 0) {
            factor *= power;
        }
        power *= power;
        shift >>= 1;
    }
    return value * factor;
}

/* Returns the double nearest to the unsigned value `value`. */
static double seal_to_binary64(seal_u128 value) {
    if (value == 0) {
        return 0.0;
    }
    int significant = 128 - __clzti2(value);
    /* Keep at most the 53 bits the mantissa holds; everything else decides how
     * the kept part is rounded. */
    int shift = significant > 53 ? significant - 53 : 0;
    seal_u128 kept = seal_shift_right(value, (unsigned)shift);
    uint64_t mantissa = seal_split(kept).low;
    double result = (double)(int64_t)mantissa;
    if (shift > 0) {
        int round = (int)(seal_split(seal_shift_right(value, (unsigned)(shift - 1))).low & 1u);
        int sticky = seal_below(value, (unsigned)(shift - 1));
        if (round != 0 && (sticky != 0 || (mantissa & 1u) != 0)) {
            /* The kept mantissa gains one; it is still at most 2^53, which a
             * double represents exactly. */
            result += 1.0;
        }
    }
    return seal_scale(result, shift);
}

/* Returns the unsigned value `value` truncated toward zero. */
static seal_u128 seal_from_binary64(double value) {
    seal_u128 result = 0;
    double power = 170141183460469231731687303715884105728.0; /* 2^127 */
    if (!(value > 0.0)) {
        return 0;
    }
    /* Peeling the value from the top is exact at every step: subtracting a power
     * of two from a double at least as large as it changes only bits the double
     * still holds, and the remainder stays below the next power. */
    for (int exponent = 127; exponent >= 0; exponent--) {
        if (value >= power) {
            value -= power;
            result += seal_shift_left(1u, (unsigned)exponent);
        }
        power *= 0.5;
    }
    return result;
}

__attribute__((visibility("default"))) double __floatuntidf(seal_u128 value) {
    return seal_to_binary64(value);
}

__attribute__((visibility("default"))) float __floatuntisf(seal_u128 value) {
    return (float)seal_to_binary64(value);
}

__attribute__((visibility("default"))) double __floattidf(seal_i128 value) {
    double wide = seal_to_binary64(seal_magnitude(value));
    return value < 0 ? -wide : wide;
}

__attribute__((visibility("default"))) float __floattisf(seal_i128 value) {
    double wide = seal_to_binary64(seal_magnitude(value));
    return (float)(value < 0 ? -wide : wide);
}

__attribute__((visibility("default"))) seal_u128 __fixunsdfti(double value) {
    return seal_from_binary64(value);
}

__attribute__((visibility("default"))) seal_u128 __fixunssfti(float value) {
    return seal_from_binary64((double)value);
}

__attribute__((visibility("default"))) seal_i128 __fixdfti(double value) {
    seal_u128 magnitude = seal_from_binary64(value < 0.0 ? -value : value);
    return value < 0.0 ? (seal_i128)((seal_u128)0 - magnitude) : (seal_i128)magnitude;
}

__attribute__((visibility("default"))) seal_i128 __fixsfti(float value) {
    return __fixdfti((double)value);
}

__attribute__((visibility("default"))) int __clzti2(seal_u128 value) {
    seal_halves halves = seal_split(value);
    if (halves.high != 0) {
        return __builtin_clzll(halves.high);
    }
    if (halves.low != 0) {
        return 64 + __builtin_clzll(halves.low);
    }
    return 128;
}

#endif /* __SIZEOF_INT128__ */
