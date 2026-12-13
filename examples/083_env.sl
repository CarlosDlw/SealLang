//! Program arguments and environment variables.
//!
//! `env::args` returns what the caller typed after the program path, `var`
//! reads one variable, and `vars` lists every variable of the process. The
//! program also writes and removes one variable to show the full round trip.

use std::env;
use std::result::Result;

func main() -> i32 {
  let arguments = env::args();
  println!("{} argument(s) after the program path", arguments.len());
  let mut index = 0usize;
  while index < arguments.len() {
    println!("  {}", arguments[index].as_str());
    index += 1;
  }

  match env::var("SEAL_EXAMPLE_MODE") {
    Result::Ok(value) => println!("SEAL_EXAMPLE_MODE={}", value.as_str()),
    Result::Err(_) => println!("SEAL_EXAMPLE_MODE is not set"),
  }

  let variables = env::vars();
  println!("{} variables in this process", variables.len());

  match env::set_var("SEAL_EXAMPLE_MODE", "bench") {
    Result::Ok(_) => println!("SEAL_EXAMPLE_MODE set to bench"),
    Result::Err(_) => println!("SEAL_EXAMPLE_MODE could not be set"),
  }
  match env::remove_var("SEAL_EXAMPLE_MODE") {
    Result::Ok(_) => println!("SEAL_EXAMPLE_MODE removed"),
    Result::Err(_) => println!("SEAL_EXAMPLE_MODE could not be removed"),
  }
  0
}
