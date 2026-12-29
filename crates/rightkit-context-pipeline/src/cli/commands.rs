use super::*;

pub fn read_request_stdin() -> Result<Vec<u8>, String> {
    let mut input = Vec::new();
    std::io::stdin()
        .read_to_end(&mut input)
        .map_err(|error| error.to_string())?;
    Ok(input)
}

pub fn emit_stdout(args: fmt::Arguments<'_>) {
    emit_stdout_fragment(args, true);
}

pub fn emit_stdout_fragment(args: fmt::Arguments<'_>, newline: bool) {
    if newline {
        std::println!("{}", args);
    } else {
        std::print!("{}", args);
    }
}
