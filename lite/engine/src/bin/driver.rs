use std::io::{self, BufRead};
fn main() -> io::Result<()> {
    for l in io::stdin().lock().lines() {
        println!("{}", twinsend::call(l?.as_bytes()));
    }
    Ok(())
}
