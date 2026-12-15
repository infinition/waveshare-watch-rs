//! BLE advertising control via raw HCI commands.
//!
//! Uses esp-radio's low-level BleConnector HCI transport (H4 framing) to advertise
//! the watch with Appearance = Smart Watch (0x00C1) and live Battery Service data (0x180F).
//! BleConnector is created lazily on toggle ON and dropped on toggle OFF so the
//! 2.4 GHz PHY and BT controller consume 0 mA when disabled.

use embedded_io::{Read, Write};

fn drain_hci<T: Read>(hci: &mut T) {
    let mut tmp = [0u8; 64];
    for _ in 0..4 {
        match hci.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

/// Start BLE advertising as "Rust Watch" with Smart Watch appearance and battery %.
pub fn start_advertising<T: Write + Read>(hci: &mut T, battery_pct: u8) -> Result<(), T::Error> {
    // 0) HCI Reset (opcode 0x0C03) for a clean controller state after fresh BleConnector::new
    hci.write_all(&[0x01, 0x03, 0x0C, 0x00])?;
    drain_hci(hci);

    // 1) LE Set Advertising Parameters (opcode 0x2006, 15 bytes)
    //    Interval: 0x0640 (1600 * 0.625 ms = 1.0 s), connectable undirected (ADV_IND)
    hci.write_all(&[
        0x01,       // H4: HCI command
        0x06, 0x20, // opcode: LE Set Advertising Parameters
        15,         // param length
        0x40, 0x06, // interval min: 1000 ms
        0x00, 0x08, // interval max: 1280 ms
        0x00,       // type: ADV_IND
        0x00,       // own addr type: public
        0x00,       // peer addr type
        0, 0, 0, 0, 0, 0,
        0x07,       // channel map: 37, 38, 39
        0x00,       // filter policy: any
    ])?;
    drain_hci(hci);

    // 2) LE Set Advertising Data (opcode 0x2008, 32 bytes param: 1 len + 31 data)
    //    AD1: Flags [len=2, 0x01, 0x06]
    //    AD2: Complete Local Name [len=11, 0x09, "Rust Watch"]
    //    AD3: Appearance [len=3, 0x19, 0xC1, 0x00] (Smart Watch = 0x00C1)
    let name = b"Rust Watch";
    let mut cmd = [0u8; 36];
    cmd[0] = 0x01;
    cmd[1] = 0x08;
    cmd[2] = 0x20;
    cmd[3] = 32;

    let mut p = 5;
    // Flags
    cmd[p] = 2;
    cmd[p + 1] = 0x01;
    cmd[p + 2] = 0x06;
    p += 3;
    // Complete Local Name
    cmd[p] = 1 + name.len() as u8;
    cmd[p + 1] = 0x09;
    cmd[p + 2..p + 2 + name.len()].copy_from_slice(name);
    p += 2 + name.len();
    // Appearance: Generic Watch / Smart Watch (0x00C1)
    cmd[p] = 3;
    cmd[p + 1] = 0x19;
    cmd[p + 2] = 0xC1;
    cmd[p + 3] = 0x00;
    p += 4;

    cmd[4] = (p - 5) as u8;
    hci.write_all(&cmd)?;
    drain_hci(hci);

    // 3) LE Set Scan Response Data (opcode 0x2009): Battery Service Data (UUID 0x180F)
    let mut scan = [0u8; 36];
    scan[0] = 0x01;
    scan[1] = 0x09;
    scan[2] = 0x20;
    scan[3] = 32;
    scan[4] = 5; // 5 significant octets
    scan[5] = 4; // AD len = 4 (type + 2-byte UUID + 1-byte battery %)
    scan[6] = 0x16; // AD type: Service Data - 16-bit UUID
    scan[7] = 0x0F; // Battery Service UUID 0x180F (LE)
    scan[8] = 0x18;
    scan[9] = battery_pct.min(100);
    hci.write_all(&scan)?;
    drain_hci(hci);

    // 4) LE Set Advertising Enable (opcode 0x200A, enable=1)
    hci.write_all(&[0x01, 0x0A, 0x20, 1, 0x01])?;
    drain_hci(hci);

    Ok(())
}

/// Stop BLE advertising cleanly before dropping BleConnector.
pub fn stop_advertising<T: Write + Read>(hci: &mut T) -> Result<(), T::Error> {
    hci.write_all(&[0x01, 0x0A, 0x20, 1, 0x00])?;
    drain_hci(hci);
    Ok(())
}
