use std::io::{self, Write};

/// ANSI color codes, or empty text where the output has no colors.
#[derive(Debug, Clone, Copy)]
pub struct Paint {
    colors: bool,
}

impl Paint {
    pub fn code(self, code: &'static str) -> &'static str {
        if self.colors { code } else { "" }
    }
}

/// The standard output, and whether to write colors to it. Without colors the text goes out as it
/// is: a file can have color codes and other control characters of its own.
pub fn output(choice: anstream::ColorChoice) -> (Box<dyn Write>, Paint) {
    let out = io::stdout();
    let choice = match choice {
        anstream::ColorChoice::Auto => anstream::AutoStream::choice(&out),
        choice => choice,
    };
    if choice == anstream::ColorChoice::Never {
        (Box::new(out.lock()), Paint { colors: false })
    } else {
        let out = anstream::AutoStream::new(out.lock(), choice);
        (Box::new(out), Paint { colors: true })
    }
}
