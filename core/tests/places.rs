mod common;
use common::*;
use duo_core::{clouds, network};

#[test]
fn addresses() {
    let p = |s: &str| network::parse(s);
    assert_eq!(p(r"\\nas\filme").as_deref(), Some(r"\\nas\filme"));
    assert_eq!(p("//nas/filme/neu/").as_deref(), Some(r"\\nas\filme\neu"));
    assert_eq!(p(" smb://nas/Meine Filme ").as_deref(), Some(r"\\nas\Meine Filme"));
    assert_eq!(p("192.168.1.5").as_deref(), Some(r"\\192.168.1.5"));
    for bad in ["", r"\\", r"C:\Windows", r"\\?\C:\x", r"\\.\C:", r"nas\\x", "zwei worte"] {
        assert_eq!(p(bad), None, "{bad}");
    }
}

#[test]
fn unreachable_places_give_a_message() {
    let d = temp();
    assert_eq!(network::connect(d.path()).unwrap(), d.path());
    assert!(network::connect(&d.path().join("fehlt")).unwrap_err().contains("Nicht gefunden"));
}

#[test]
fn own_shares_and_clouds_can_be_listed() {
    // Versteckte Freigaben wie C$ gehören nicht in die Liste.
    if let Ok(list) = network::shares(r"\\localhost", false) {
        assert!(list.iter().all(|n| !n.ends_with('$')));
    }
    for c in clouds::list() {
        assert!(c.path.is_dir() && !c.name.is_empty() && !c.name.starts_with('@'));
    }
}