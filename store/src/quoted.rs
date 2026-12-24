//! Names for people, and for the shell.

/// The bytes as bash and zsh take them for one word: `name`, `'a name'`, or `$'one\ntwo\xff'`. All that can't be seen, or that joins
/// another character, is given by its bytes, so two names that differ also look different, but for letters that two alphabets share.
pub fn quoted(text: &[u8]) -> String {
    let mut escaped = String::new();
    let mut needs_escapes = false;
    let mut is_plain = !text.is_empty();
    for chunk in text.utf8_chunks() {
        for character in chunk.valid().chars() {
            is_plain &= character.is_alphanumeric() || "/._-+,:@%".contains(character);
            match character {
                // Between plain quotes it stands for itself, so it is no reason for escapes.
                '\\' => escaped.push_str("\\\\"),
                ' ' | '"' => escaped.push(character),
                _ if character.escape_debug().next() == Some(character) => escaped.push(character),
                _ => {
                    needs_escapes = true;
                    match character {
                        '\n' => escaped.push_str("\\n"),
                        '\'' => escaped.push_str("\\'"),
                        _ => push_bytes(&mut escaped, character.encode_utf8(&mut [0; 4]).as_bytes()),
                    }
                }
            }
        }
        needs_escapes |= !chunk.invalid().is_empty();
        push_bytes(&mut escaped, chunk.invalid());
    }
    match str::from_utf8(text) {
        Ok(text) if is_plain && !needs_escapes => text.to_string(),
        Ok(text) if !needs_escapes => format!("'{text}'"),
        _ => format!("$'{escaped}'"),
    }
}

fn push_bytes(text: &mut String, bytes: &[u8]) {
    for byte in bytes {
        text.push_str(&format!("\\x{byte:02x}"));
    }
}
