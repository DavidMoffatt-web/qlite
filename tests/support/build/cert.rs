//! Builds certificates and key stores.
#![allow(dead_code)]

use crate::support::der::{self, cert as make_cert, CertSpec, C, CN, O};

pub const ROOT: &[(&str, &str)] = &[(C, "GB"), (O, "Harbour Trust"), (CN, "Harbour Root CA")];

pub const LEAF: &[(&str, &str)] = &[(O, "Example Ltd"), (CN, "www.example.test")];

pub fn root() -> Vec<u8> {
    make_cert(&CertSpec { subject: ROOT, issuer: ROOT, serial: &[0x01], from: "200101000000Z", until: "450101000000Z", ca: true, dns: &[], code_signing: false })
}

pub fn leaf(until: &str) -> Vec<u8> {
    make_cert(&CertSpec {
        subject: LEAF,
        issuer: ROOT,
        serial: &[0x00, 0x9A, 0x51],
        from: "250101120000Z",
        until,
        ca: false,
        dns: &["www.example.test", "example.test"],
        code_signing: false,
    })
}

pub fn pfx(salt: &[u8]) -> Vec<u8> {
    use der::{explicit, int, octets, oid, seq};
    let data = |inner: Vec<u8>| seq(&[oid("1.2.840.113549.1.7.1"), explicit(0, &octets(&inner))]);
    let cert_bag = seq(&[oid("1.2.840.113549.1.12.10.1.3"), explicit(0, &seq(&[oid("1.2.840.113549.1.9.22.1"), explicit(0, &octets(&root()))]))]);
    let key_bag = seq(&[oid("1.2.840.113549.1.12.10.1.2"), explicit(0, &seq(&[seq(&[oid("1.2.840.113549.1.5.13")]), octets(&[7; 32])]))]);
    let locked = seq(&[oid("1.2.840.113549.1.7.6"), explicit(0, &seq(&[int(&[0])]))]);
    let safe = seq(&[data(seq(&[cert_bag, key_bag])), locked]);
    let mac = seq(&[seq(&[seq(&[oid("2.16.840.1.101.3.4.2.1")]), octets(&[0; 32])]), octets(salt), int(&[0x08, 0x00])]);
    seq(&[int(&[3]), data(safe), mac])
}
