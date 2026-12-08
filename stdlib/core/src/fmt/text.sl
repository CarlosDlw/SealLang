module fmt;

use result::Result;

impl Format<Human> for *str {
  func fmt(self: **str, f: *mut Formatter) -> Result<(), Error> {
    let text: *str = *self;
    f.text(text)
  }

  func supports(self: **str, spec: Spec) -> bool {
    text_supports(spec)
  }

  func kind(self: **str) -> ValueKind {
    ValueKind::Text
  }
}

impl Format<Developer> for *str {
  func fmt(self: **str, f: *mut Formatter) -> Result<(), Error> {
    let text: *str = *self;
    f.debug_text(text)
  }

  func supports(self: **str, spec: Spec) -> bool {
    text_supports(spec)
  }

  func kind(self: **str) -> ValueKind {
    ValueKind::Text
  }
}
