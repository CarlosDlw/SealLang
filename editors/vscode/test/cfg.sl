//! Configuration gating.
cfg(target.os == "linux") module app::native;

cfg(feature("extra")) use app::extra::Helper;
cfg(test) public func helper() -> i32 { 1 }
