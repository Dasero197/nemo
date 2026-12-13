//! Encodage base64 standard (RFC 4648) sans dépendance externe, pour les envois inline.

/// Longueur de l'encodage base64 standard avec remplissage.
pub(super) fn base64_encoded_len(length: usize) -> Option<usize> {
    length.div_ceil(3).checked_mul(4)
}

/// Encodage base64 standard (RFC 4648, section 4) avec remplissage.
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let symbol = |index: u32| char::from(ALPHABET[usize::try_from(index & 0x3f).unwrap_or(0)]);
    let mut output = String::with_capacity(base64_encoded_len(bytes.len()).unwrap_or(0));
    for chunk in bytes.chunks(3) {
        let first = chunk.first().copied().map_or(0, u32::from);
        let second = chunk.get(1).copied().map(u32::from);
        let third = chunk.get(2).copied().map(u32::from);
        let triple = (first << 16) | (second.unwrap_or(0) << 8) | third.unwrap_or(0);
        output.push(symbol(triple >> 18));
        output.push(symbol(triple >> 12));
        output.push(if second.is_some() { symbol(triple >> 6) } else { '=' });
        output.push(if third.is_some() { symbol(triple) } else { '=' });
    }
    output
}
