use std::io::{self, BufRead};
fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let decoded = memoweave_sync::SyncMessage::decode(line.as_bytes());
        match decoded {
            Ok(m) => println!("{}", String::from_utf8(m.encode().unwrap()).unwrap()),
            Err(_) => println!("null"),
        }
    }
}
