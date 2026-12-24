//! Names for people, and for the shell.

/// The bytes as bash and zsh take them for one word: `name`, `'a name'`, or `$'one\ntwo\xff'`. All that can't be seen, or that joins
/// another character, is given by its bytes, so two names that differ also look different, but for letters that two alphabets share.
pub fn quoted(text: &[u8]) -> String {
    let mut inside = String::new();
    let mut is_escaped = false;
    let mut is_plain = !text.is_empty();
    for chunk in text.utf8_chunks() {
        for character in chunk.valid().chars() {
            let is_shown = character == ' ' || character.escape_debug().next() == Some(character);
            if is_shown {
                is_plain &= character.is_alphanumeric() || "/._-+,:@%".contains(character);
                inside.push(character);
                continue;
            }
            is_escaped = true;
            match character {
                '\n' => inside.push_str("\\n"),
                '\'' | '\\' => inside.extend(['\\', character]),
                // It needs no escape in there.
                '"' => inside.push('"'),
                _ => push_bytes(&mut inside, character.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        is_escaped |= !chunk.invalid().is_empty();
        push_bytes(&mut inside, chunk.invalid());
    }
    match (is_escaped, is_plain) {
        (true, _) => format!("$'{inside}'"),
        (false, true) => inside,
        (false, false) => format!("'{inside}'"),
    }
}

fn push_bytes(text: &mut String, bytes: &[u8]) {
    for byte in bytes {
        text.push_str(&format!("\\x{byte:02x}"));
    }
}
