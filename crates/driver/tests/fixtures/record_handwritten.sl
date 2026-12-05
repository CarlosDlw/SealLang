public struct Record {
    value: i32,
}

impl Record {
    public func new(value: i32) -> Record {
        Record { value: value }
    }

    public func get(self: *Record) -> i32 {
        (*self).value
    }
}

public func make_record(value: i32) -> Record {
    Record::new(value)
}

func main() -> i32 {
    let value = make_record(7);
    value.get()
}
