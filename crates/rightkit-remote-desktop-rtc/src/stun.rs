//! The one STUN exchange `str0m` leaves to its caller: learning our reflexive address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const MAGIC: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];

pub(crate) type Transaction = [u8; 12];

pub(crate) fn binding_request(transaction: &Transaction) -> [u8; 20] {
    let mut message = [0; 20];
    message[1] = 0x01;
    message[4..8].copy_from_slice(&MAGIC);
    message[8..].copy_from_slice(transaction);
    message
}

pub(crate) fn binding_response(message: &[u8]) -> Option<(Transaction, SocketAddr)> {
    if message.len() < 20 || message[..2] != [0x01, 0x01] || message[4..8] != MAGIC {
        return None;
    }
    let transaction: Transaction = message[8..20].try_into().ok()?;
    let mut rest = &message[20..];
    while rest.len() >= 4 {
        let kind = u16::from_be_bytes([rest[0], rest[1]]);
        let length = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
        let value = rest.get(4..4 + length)?;
        if kind == 0x0020 {
            return xor_address(value, &message[4..20]).map(|address| (transaction, address));
        }
        rest = rest.get(4 + length.next_multiple_of(4)..)?;
    }
    None
}

fn xor_address(value: &[u8], key: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*value.get(2)?, *value.get(3)?]) ^ 0x2112;
    let mut bytes: Vec<u8> = value.get(4..)?.to_vec();
    for (byte, key) in bytes.iter_mut().zip(key) {
        *byte ^= key;
    }
    let ip = match (value.get(1)?, bytes.len()) {
        (1, 4) => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        (2, 16) => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_response_gives_the_mapped_address_and_truncation_gives_nothing() {
        let transaction = [7; 12];
        let mut response = binding_request(&transaction).to_vec();
        response[0] = 0x01;
        response[3] = 12;
        response.extend([0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0x11, 0x2B]);
        response.extend([203 ^ 0x21, 0x12, 113 ^ 0xA4, 9 ^ 0x42]);
        assert_eq!(
            binding_response(&response),
            Some((transaction, "203.0.113.9:12345".parse().unwrap()))
        );
        assert_eq!(binding_response(&response[..28]), None);
    }
}
