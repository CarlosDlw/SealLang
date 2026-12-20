//! Option-returning integer methods.
//!
//! These methods are ordinary `const func` implementations in `core`. They
//! compose the primitive catalog operations (`overflowing_*`, `wrapping_*`,
//! bit queries, and `Self::BITS`) and never duplicate arithmetic with
//! unchecked casts. Every method returns `Option::None` for the failure named
//! in its contract instead of wrapping, panicking, or returning a negative
//! duration-like sentinel.

module numeric;

use option::Option;

/// Generates the checked methods shared by signed integer types.
macro signed_checked -> item {
  ($ty:ty) => {
    impl $ty {
      /// Returns `self + rhs`, or `Option::None` on overflow.
      public const func checked_add(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_add(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self - rhs`, or `Option::None` on overflow.
      public const func checked_sub(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_sub(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self * rhs`, or `Option::None` on overflow.
      public const func checked_mul(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_mul(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self / rhs`, or `Option::None` on zero divisor or overflow.
      public const func checked_div(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_div(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the Euclidean quotient, or `Option::None` on zero divisor or
      /// overflow.
      public const func checked_div_euclid(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_div_euclid(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self % rhs`, or `Option::None` on zero divisor or overflow.
      public const func checked_rem(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_rem(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the Euclidean remainder, or `Option::None` on zero divisor or
      /// overflow.
      public const func checked_rem_euclid(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_rem_euclid(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `-self`, or `Option::None` when the negation overflows.
      public const func checked_neg(self: $ty) -> Option<$ty> {
        let result = self.overflowing_neg();
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self << rhs` for `rhs < N`, or `Option::None` otherwise.
      public const func checked_shl(self: $ty, rhs: u32) -> Option<$ty> {
        let result = self.overflowing_shl(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self >> rhs` for `rhs < N`, or `Option::None` otherwise.
      public const func checked_shr(self: $ty, rhs: u32) -> Option<$ty> {
        let result = self.overflowing_shr(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self.pow(exp)`, or `Option::None` on overflow.
      public const func checked_pow(self: $ty, exp: u32) -> Option<$ty> {
        let result = self.overflowing_pow(exp);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the next multiple of `rhs`, or `Option::None` on a zero
      /// divisor or overflow. Positive `rhs` rounds toward positive infinity;
      /// negative `rhs` rounds toward negative infinity.
      public const func checked_next_multiple_of(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        if rhs == -1 {
          return Option::Some(self);
        }
        let remainder = self.rem_euclid(rhs);
        if remainder == 0 {
          return Option::Some(self);
        }
        let next = if rhs > 0 {
          self.overflowing_add(rhs - remainder)
        } else {
          self.overflowing_sub(remainder)
        };
        if next.1 {
          Option::None
        } else {
          Option::Some(next.0)
        }
      }

      /// Returns the floor logarithm in `base`, or `Option::None` when `self`
      /// is not positive or `base < 2`.
      public const func checked_ilog(self: $ty, base: $ty) -> Option<u32> {
        if self <= 0 || base < 2 {
          return Option::None;
        }
        Option::Some(self.ilog(base))
      }

      /// Returns the floor base-2 logarithm, or `Option::None` when `self` is
      /// not positive.
      public const func checked_ilog2(self: $ty) -> Option<u32> {
        if self <= 0 {
          return Option::None;
        }
        Option::Some(self.ilog2())
      }

      /// Returns the floor base-10 logarithm, or `Option::None` when `self` is
      /// not positive.
      public const func checked_ilog10(self: $ty) -> Option<u32> {
        if self <= 0 {
          return Option::None;
        }
        Option::Some(self.ilog10())
      }

      /// Returns the index of the highest set bit, or `Option::None` for zero.
      public const func highest_one(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.bit_width() - 1)
      }

      /// Returns the index of the lowest set bit, or `Option::None` for zero.
      public const func lowest_one(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.trailing_zeros())
      }

      /// Returns the quotient when `rhs` divides `self` exactly, or
      /// `Option::None` for a zero divisor, overflow, or a non-zero remainder.
      public const func checked_div_exact(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let quotient = self.overflowing_div(rhs);
        if quotient.1 {
          return Option::None;
        }
        let remainder = self.overflowing_rem(rhs);
        if remainder.1 || remainder.0 != 0 {
          return Option::None;
        }
        Option::Some(quotient.0)
      }
    }
  };
}

/// Generates the checked methods shared by unsigned integer types.
macro unsigned_checked -> item {
  ($ty:ty, $signed:ty) => {
    impl $ty {
      /// Returns `self + rhs`, or `Option::None` on overflow.
      public const func checked_add(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_add(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self + rhs` with a signed same-width right-hand side, or
      /// `Option::None` on overflow.
      public const func checked_add_signed(self: $ty, rhs: $signed) -> Option<$ty> {
        let result = self.overflowing_add_signed(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self - rhs`, or `Option::None` on overflow.
      public const func checked_sub(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_sub(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self - rhs` with a signed same-width right-hand side, or
      /// `Option::None` on overflow.
      public const func checked_sub_signed(self: $ty, rhs: $signed) -> Option<$ty> {
        let result = self.overflowing_sub_signed(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self * rhs`, or `Option::None` on overflow.
      public const func checked_mul(self: $ty, rhs: $ty) -> Option<$ty> {
        let result = self.overflowing_mul(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self / rhs`, or `Option::None` on zero divisor.
      public const func checked_div(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_div(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the Euclidean quotient, or `Option::None` on zero divisor.
      public const func checked_div_euclid(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_div_euclid(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self % rhs`, or `Option::None` on zero divisor.
      public const func checked_rem(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_rem(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the Euclidean remainder, or `Option::None` on zero divisor.
      public const func checked_rem_euclid(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let result = self.overflowing_rem_euclid(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `-self`, or `Option::None` when the value is non-zero.
      public const func checked_neg(self: $ty) -> Option<$ty> {
        let result = self.overflowing_neg();
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self << rhs` for `rhs < N`, or `Option::None` otherwise.
      public const func checked_shl(self: $ty, rhs: u32) -> Option<$ty> {
        let result = self.overflowing_shl(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self >> rhs` for `rhs < N`, or `Option::None` otherwise.
      public const func checked_shr(self: $ty, rhs: u32) -> Option<$ty> {
        let result = self.overflowing_shr(rhs);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns `self.pow(exp)`, or `Option::None` on overflow.
      public const func checked_pow(self: $ty, exp: u32) -> Option<$ty> {
        let result = self.overflowing_pow(exp);
        if result.1 {
          Option::None
        } else {
          Option::Some(result.0)
        }
      }

      /// Returns the next multiple of `rhs`, or `Option::None` on a zero
      /// divisor or overflow.
      public const func checked_next_multiple_of(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let remainder = self.overflowing_rem(rhs);
        if remainder.1 {
          return Option::None;
        }
        if remainder.0 == 0 {
          return Option::Some(self);
        }
        let delta = rhs.wrapping_sub(remainder.0);
        let next = self.overflowing_add(delta);
        if next.1 {
          Option::None
        } else {
          Option::Some(next.0)
        }
      }

      /// Returns the smallest power of two at least `self`, or `Option::None`
      /// when it does not fit in this type.
      public const func checked_next_power_of_two(self: $ty) -> Option<$ty> {
        if self <= 1 {
          return Option::Some(1);
        }
        let limit = Self::MAX / 2 + 1;
        if self > limit {
          return Option::None;
        }
        Option::Some(self.next_power_of_two())
      }

      /// Returns the signed difference `self - rhs`, or `Option::None` when it
      /// does not fit in the signed same-width type.
      public const func checked_signed_diff(self: $ty, rhs: $ty) -> Option<$signed> {
        let limit = Self::MAX / 2;
        let minimum_limit = limit + 1;
        if self >= rhs {
          let difference = self - rhs;
          if difference > limit {
            return Option::None;
          }
          let signed: $signed = difference.cast_signed();
          return Option::Some(signed);
        }
        let difference = rhs - self;
        if difference > minimum_limit {
          return Option::None;
        }
        if difference == minimum_limit {
          let minimum: $signed = difference.cast_signed();
          return Option::Some(minimum);
        }
        let signed: $signed = difference.cast_signed();
        Option::Some(-signed)
      }

      /// Returns the value as the signed same-width type, or `Option::None`
      /// when it exceeds the signed maximum.
      public const func checked_cast_signed(self: $ty) -> Option<$signed> {
        let signed: $signed = self.cast_signed();
        if signed < 0 {
          Option::None
        } else {
          Option::Some(signed)
        }
      }

      /// Returns the floor logarithm in `base`, or `Option::None` when `self`
      /// is zero or `base < 2`.
      public const func checked_ilog(self: $ty, base: $ty) -> Option<u32> {
        if self == 0 || base < 2 {
          return Option::None;
        }
        Option::Some(self.ilog(base))
      }

      /// Returns the floor base-2 logarithm, or `Option::None` for zero.
      public const func checked_ilog2(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.ilog2())
      }

      /// Returns the floor base-10 logarithm, or `Option::None` for zero.
      public const func checked_ilog10(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.ilog10())
      }

      /// Returns the index of the highest set bit, or `Option::None` for zero.
      public const func highest_one(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.bit_width() - 1)
      }

      /// Returns the index of the lowest set bit, or `Option::None` for zero.
      public const func lowest_one(self: $ty) -> Option<u32> {
        if self == 0 {
          return Option::None;
        }
        Option::Some(self.trailing_zeros())
      }

      /// Returns the quotient when `rhs` divides `self` exactly, or
      /// `Option::None` for a zero divisor or a non-zero remainder.
      public const func checked_div_exact(self: $ty, rhs: $ty) -> Option<$ty> {
        if rhs == 0 {
          return Option::None;
        }
        let quotient = self.overflowing_div(rhs);
        if quotient.1 {
          return Option::None;
        }
        let remainder = self.overflowing_rem(rhs);
        if remainder.1 || remainder.0 != 0 {
          return Option::None;
        }
        Option::Some(quotient.0)
      }
    }
  };
}

signed_checked!(i8);
signed_checked!(i16);
signed_checked!(i32);
signed_checked!(i64);
signed_checked!(i128);
signed_checked!(isize);

unsigned_checked!(u8, i8);
unsigned_checked!(u16, i16);
unsigned_checked!(u32, i32);
unsigned_checked!(u64, i64);
unsigned_checked!(u128, i128);
unsigned_checked!(usize, isize);
