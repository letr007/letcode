use super::can_show_pairing_qr;

#[test]
fn pairing_qr_requires_an_address_for_other_devices() {
    for addr in ["127.0.0.1:8765", "[::1]:8765", "0.0.0.0:8765", "[::]:8765"] {
        let addr = addr.parse().unwrap();
        assert!(!can_show_pairing_qr(addr, None));
        assert!(can_show_pairing_qr(
            addr,
            Some("https://letcode.example.test")
        ));
    }
    let lan = "192.168.1.50:8765".parse().unwrap();
    assert!(can_show_pairing_qr(lan, None));
    for url in [
        "http://localhost:8765",
        "http://[::1]:8765",
        "http://0.0.0.0:8765",
    ] {
        assert!(!can_show_pairing_qr(lan, Some(url)));
    }
}
