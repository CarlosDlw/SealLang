use commandbench::step;

test func noisy_output() {
  let mut index = 0;
  while index < 4000 {
    println!("noise {} {}", index, step(10));
    index = index + 1;
  }
  assert_eq!(step(10), 45);
}
