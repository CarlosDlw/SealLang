macro make -> expr { () => 41 + 1 }

func main() -> i32 { make!() as i32 }
