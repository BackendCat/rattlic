//! Exercise the machine code in a proved build. The padding before a text varies its alignment.

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let records = std::fs::read(&arguments[1]).unwrap();
    let mut remaining = records.as_slice();
    let mut answers = Vec::new();

    while let Some((header, rest)) = remaining.split_first_chunk::<57>() {
        let mut key = [0; 32];
        let mut iv = [0; 16];
        let mut size = [0; 4];
        let mut count = [0; 4];
        key.copy_from_slice(&header[..32]);
        iv.copy_from_slice(&header[32..48]);
        size.copy_from_slice(&header[48..52]);
        count.copy_from_slice(&header[52..56]);

        let (text, after) = rest[header[56] as usize..].split_at(u32::from_le_bytes(size) as usize);
        let mut encrypted = rattlic_aes::aes256_ctr(&key, &iv, text);
        for _ in 1..u32::from_le_bytes(count) {
            encrypted = rattlic_aes::aes256_ctr(&key, &iv, &encrypted);
        }
        answers.extend_from_slice(&encrypted);
        remaining = after;
    }
    assert!(remaining.is_empty());
    std::fs::write(&arguments[2], &answers).unwrap();
}
