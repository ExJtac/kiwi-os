//! Explicit lab boot actions. Normal builds perform no writes or outbound
//! network requests during initialization.
use crate::{
    net::{Endpoint, Link},
    serial,
    storage::{Store, MAX_FILE_BYTES},
    virtio::net::Network,
};

pub fn storage(store: &mut Store<'_>) -> Result<(), &'static str> {
    const NAME: &str = "boot.txt";
    const FIRST: &[u8] = b"Kiwi saved this file.";
    const SECOND: &[u8] = b"Kiwi updated this file.";
    let mut buffer = [0; MAX_FILE_BYTES];
    match store.read(NAME, &mut buffer)?.map(|size| &buffer[..size]) {
        None => {
            store.write(NAME, FIRST)?;
            serial::line("Kiwi OS: committed boot.txt generation 1");
        }
        Some(contents) if contents == FIRST => {
            serial::line("Kiwi OS: recovered boot.txt generation 1");
            store.write(NAME, SECOND)?;
            serial::line("Kiwi OS: committed boot.txt generation 2");
        }
        Some(contents) if contents == SECOND => {
            serial::line("Kiwi OS: recovered boot.txt generation 2");
        }
        Some(_) => return Err("unexpected content in the lab volume"),
    }
    Ok(())
}

pub fn network(network: &mut Network) -> Result<(), &'static str> {
    // Documentation-only addresses on a QEMU socket linked to a test peer.
    let guest = Endpoint {
        address: [192, 0, 2, 2],
        port: 37001,
    };
    let peer = Endpoint {
        address: [192, 0, 2, 1],
        port: 37002,
    };
    let mut link = Link::new(network, guest, peer);
    link.resolve()?;
    link.send(b"kiwi-udp")?;
    let mut buffer = [0; 32];
    let received = link.receive(&mut buffer)?;
    if &buffer[..received] != b"peer-ack" {
        return Err("unexpected UDP reply from the lab peer");
    }
    serial::line("Kiwi OS: ARP and IPv4 UDP round trip passed");
    Ok(())
}
