//! Pure-Rust USB MIDI transport for `soundy-desktop` (WinMM on Windows,
//! clean no-op stub on other desktop targets).
//!
//! Bridges incoming hardware controller / Android phone MIDI CC, NoteOn, and
//! Soundy SysEx messages into `MidiEvent::Packet` while streaming outgoing
//! state snapshots back over any active MIDI Out port.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use soundy_core::midi_proto::{
    encode_info_sysex, encode_ping_sysex, encode_pong_sysex, encode_state_sysex, MidiPacket,
    MidiStatusSummary, MidiStreamParser,
};
use soundy_core::{DesktopState, InfoResponse};

pub enum MidiCommand {
    Scan,
    SendState(DesktopState),
    SendInfo(InfoResponse),
    Shutdown,
}

pub enum MidiEvent {
    Status(MidiStatusSummary),
    Packet(MidiPacket),
}

pub struct MidiHandle {
    tx: Sender<MidiCommand>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MidiHandle {
    pub fn spawn() -> (Self, Receiver<MidiEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("soundy-midi".to_string())
            .spawn(move || run_midi(cmd_rx, ev_tx))
            .ok();
        (Self { tx: cmd_tx, thread }, ev_rx)
    }

    pub fn scan(&self) {
        let _ = self.tx.send(MidiCommand::Scan);
    }

    pub fn send_state(&self, state: DesktopState) {
        let _ = self.tx.send(MidiCommand::SendState(state));
    }

    pub fn send_info(&self, info: InfoResponse) {
        let _ = self.tx.send(MidiCommand::SendInfo(info));
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(MidiCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MidiHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
fn run_midi(cmd_rx: Receiver<MidiCommand>, ev_tx: Sender<MidiEvent>) {
    winmm::worker(cmd_rx, ev_tx);
}

#[cfg(not(target_os = "windows"))]
fn run_midi(cmd_rx: Receiver<MidiCommand>, ev_tx: Sender<MidiEvent>) {
    let _ = ev_tx.send(MidiEvent::Status(MidiStatusSummary {
        note: Some("USB MIDI bridge is only built for Windows WinMM".to_string()),
        ..Default::default()
    }));
    while let Ok(cmd) = cmd_rx.recv() {
        if matches!(cmd, MidiCommand::Shutdown) {
            break;
        }
    }
}

#[cfg(target_os = "windows")]
mod winmm {
    use super::*;
    use std::ffi::c_void;
    use std::pin::Pin;
    use std::ptr::null_mut;

    const MMSYSERR_NOERROR: u32 = 0;
    const CALLBACK_FUNCTION: u32 = 0x0003_0000;
    const MIM_DATA: u32 = 0x03C3;
    const MIM_LONGDATA: u32 = 0x03C4;
    const MHDR_DONE: u32 = 0x0000_0001;
    const SYSEX_BUF_LEN: usize = 32 * 1024;

    #[repr(C)]
    struct MidiInCapsW {
        w_mid: u16,
        w_pid: u16,
        v_driver_version: u32,
        sz_pname: [u16; 32],
        dw_support: u32,
    }

    #[repr(C)]
    struct MidiOutCapsW {
        w_mid: u16,
        w_pid: u16,
        v_driver_version: u32,
        sz_pname: [u16; 32],
        w_technology: u16,
        w_voices: u16,
        w_notes: u16,
        w_channel_mask: u16,
        dw_support: u32,
    }

    #[repr(C)]
    struct MidiHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        lp_next: *mut MidiHdr,
        reserved: usize,
        dw_offset: u32,
        dw_reserved: [usize; 8],
    }

    #[link(name = "winmm")]
    extern "system" {
        fn midiInGetNumDevs() -> u32;
        fn midiInGetDevCapsW(u_device_id: usize, pmic: *mut MidiInCapsW, cbmic: u32) -> u32;
        fn midiInOpen(
            phmi: *mut isize,
            u_device_id: usize,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn midiInPrepareHeader(hmi: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiInUnprepareHeader(hmi: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiInAddBuffer(hmi: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiInStart(hmi: isize) -> u32;
        fn midiInStop(hmi: isize) -> u32;
        fn midiInReset(hmi: isize) -> u32;
        fn midiInClose(hmi: isize) -> u32;

        fn midiOutGetNumDevs() -> u32;
        fn midiOutGetDevCapsW(u_device_id: usize, pmoc: *mut MidiOutCapsW, cbmoc: u32) -> u32;
        fn midiOutOpen(
            phmo: *mut isize,
            u_device_id: usize,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> u32;
        fn midiOutPrepareHeader(hmo: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiOutUnprepareHeader(hmo: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiOutLongMsg(hmo: isize, pmh: *mut MidiHdr, cbmh: u32) -> u32;
        fn midiOutReset(hmo: isize) -> u32;
        fn midiOutClose(hmo: isize) -> u32;
    }

    enum RawRx {
        Short([u8; 3]),
        SysEx { idx: usize, bytes: Vec<u8> },
    }

    struct CallbackCtx {
        tx: Sender<RawRx>,
    }

    extern "system" fn midi_in_proc(
        _h_midi_in: isize,
        w_msg: u32,
        dw_instance: usize,
        dw_param1: usize,
        _dw_param2: usize,
    ) {
        if dw_instance == 0 {
            return;
        }
        unsafe {
            let ctx = &*(dw_instance as *const CallbackCtx);
            match w_msg {
                MIM_DATA => {
                    let b0 = (dw_param1 & 0xFF) as u8;
                    let b1 = ((dw_param1 >> 8) & 0xFF) as u8;
                    let b2 = ((dw_param1 >> 16) & 0xFF) as u8;
                    let _ = ctx.tx.send(RawRx::Short([b0, b1, b2]));
                }
                MIM_LONGDATA => {
                    let hdr = &*(dw_param1 as *const MidiHdr);
                    let len = (hdr.dw_bytes_recorded as usize).min(hdr.dw_buffer_length as usize);
                    let bytes = if len > 0 && !hdr.lp_data.is_null() {
                        std::slice::from_raw_parts(hdr.lp_data, len).to_vec()
                    } else {
                        Vec::new()
                    };
                    let _ = ctx.tx.send(RawRx::SysEx {
                        idx: hdr.dw_user,
                        bytes,
                    });
                }
                _ => {}
            }
        }
    }

    fn utf16_name(buf: &[u16; 32]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    }

    fn list_inputs() -> Vec<(usize, String)> {
        let n = unsafe { midiInGetNumDevs() } as usize;
        let mut out = Vec::new();
        for i in 0..n {
            let mut caps = unsafe { std::mem::zeroed::<MidiInCapsW>() };
            if unsafe { midiInGetDevCapsW(i, &mut caps, std::mem::size_of::<MidiInCapsW>() as u32) }
                == MMSYSERR_NOERROR
            {
                let name = utf16_name(&caps.sz_pname);
                if !name.is_empty() {
                    out.push((i, name));
                }
            }
        }
        out
    }

    fn list_outputs() -> Vec<(usize, String)> {
        let n = unsafe { midiOutGetNumDevs() } as usize;
        let mut out = Vec::new();
        for i in 0..n {
            let mut caps = unsafe { std::mem::zeroed::<MidiOutCapsW>() };
            if unsafe {
                midiOutGetDevCapsW(i, &mut caps, std::mem::size_of::<MidiOutCapsW>() as u32)
            } == MMSYSERR_NOERROR
            {
                let name = utf16_name(&caps.sz_pname);
                // Ignore built-in Microsoft GS Wavetable Synth output.
                if !name.is_empty() && !name.eq_ignore_ascii_case("Microsoft GS Wavetable Synth") {
                    out.push((i, name));
                }
            }
        }
        out
    }

    fn port_score(name: &str) -> i32 {
        let low = name.to_ascii_lowercase();
        let mut score = 0;
        for kw in ["android", "phone", "pixel", "samsung", "usb", "soundy"] {
            if low.contains(kw) {
                score += 10;
            }
        }
        score
    }

    struct InSlot {
        handle: isize,
        name: String,
        _cb_ctx: Box<CallbackCtx>,
        hdrs: [Box<MidiHdr>; 2],
        bufs: [Pin<Box<[u8; SYSEX_BUF_LEN]>>; 2],
    }

    impl InSlot {
        fn open(dev_id: usize, name: String, raw_tx: Sender<RawRx>) -> Option<Self> {
            let cb_ctx = Box::new(CallbackCtx { tx: raw_tx });
            let ctx_ptr = cb_ctx.as_ref() as *const CallbackCtx as usize;
            let mut handle: isize = 0;
            let res = unsafe {
                midiInOpen(
                    &mut handle,
                    dev_id,
                    midi_in_proc as *const c_void as usize,
                    ctx_ptr,
                    CALLBACK_FUNCTION,
                )
            };
            if res != MMSYSERR_NOERROR || handle == 0 {
                return None;
            }
            let mut bufs = [
                Box::pin([0u8; SYSEX_BUF_LEN]),
                Box::pin([0u8; SYSEX_BUF_LEN]),
            ];
            let mut hdrs = [
                Box::new(unsafe { std::mem::zeroed::<MidiHdr>() }),
                Box::new(unsafe { std::mem::zeroed::<MidiHdr>() }),
            ];
            for (idx, (hdr, buf)) in hdrs.iter_mut().zip(bufs.iter_mut()).enumerate() {
                hdr.lp_data = buf.as_mut_ptr();
                hdr.dw_buffer_length = SYSEX_BUF_LEN as u32;
                hdr.dw_user = idx;
                let hdr_ptr = hdr.as_mut() as *mut MidiHdr;
                unsafe {
                    let _ = midiInPrepareHeader(
                        handle,
                        hdr_ptr,
                        std::mem::size_of::<MidiHdr>() as u32,
                    );
                    let _ = midiInAddBuffer(
                        handle,
                        hdr_ptr,
                        std::mem::size_of::<MidiHdr>() as u32,
                    );
                }
            }
            unsafe {
                midiInStart(handle);
            }
            Some(Self {
                handle,
                name,
                _cb_ctx: cb_ctx,
                hdrs,
                bufs,
            })
        }

        fn requeue_buffer(&mut self, idx: usize) {
            if idx >= self.hdrs.len() {
                return;
            }
            let hdr_ptr = self.hdrs[idx].as_mut() as *mut MidiHdr;
            let sz = std::mem::size_of::<MidiHdr>() as u32;
            unsafe {
                let _ = midiInUnprepareHeader(self.handle, hdr_ptr, sz);
                self.hdrs[idx] = std::mem::zeroed();
                self.hdrs[idx].lp_data = self.bufs[idx].as_mut_ptr();
                self.hdrs[idx].dw_buffer_length = SYSEX_BUF_LEN as u32;
                self.hdrs[idx].dw_user = idx;
                let hdr_ptr = self.hdrs[idx].as_mut() as *mut MidiHdr;
                let _ = midiInPrepareHeader(self.handle, hdr_ptr, sz);
                let _ = midiInAddBuffer(self.handle, hdr_ptr, sz);
            }
        }
    }

    impl Drop for InSlot {
        fn drop(&mut self) {
            unsafe {
                let _ = midiInStop(self.handle);
                let _ = midiInReset(self.handle);
                for hdr in &mut self.hdrs {
                    let _ = midiInUnprepareHeader(
                        self.handle,
                        hdr.as_mut(),
                        std::mem::size_of::<MidiHdr>() as u32,
                    );
                }
                let _ = midiInClose(self.handle);
            }
        }
    }

    struct OutSlot {
        handle: isize,
        _name: String,
    }

    impl OutSlot {
        fn open(dev_id: usize, name: String) -> Option<Self> {
            let mut handle: isize = 0;
            let res = unsafe { midiOutOpen(&mut handle, dev_id, 0, 0, 0) };
            if res != MMSYSERR_NOERROR || handle == 0 {
                return None;
            }
            Some(Self {
                handle,
                _name: name,
            })
        }

        fn send_sysex(&self, mut data: Vec<u8>) -> bool {
            if data.is_empty() {
                return false;
            }
            unsafe {
                let mut hdr = std::mem::zeroed::<MidiHdr>();
                hdr.lp_data = data.as_mut_ptr();
                hdr.dw_buffer_length = data.len() as u32;
                let sz = std::mem::size_of::<MidiHdr>() as u32;
                if midiOutPrepareHeader(self.handle, &mut hdr, sz) != MMSYSERR_NOERROR {
                    return false;
                }
                let ok = midiOutLongMsg(self.handle, &mut hdr, sz) == MMSYSERR_NOERROR;
                // Wait briefly for driver transfer before unpreparing header cleanly.
                let start = Instant::now();
                while ok && (hdr.dw_flags & MHDR_DONE) == 0 && start.elapsed() < Duration::from_millis(80) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let _ = midiOutUnprepareHeader(self.handle, &mut hdr, sz);
                ok
            }
        }
    }

    impl Drop for OutSlot {
        fn drop(&mut self) {
            unsafe {
                let _ = midiOutReset(self.handle);
                let _ = midiOutClose(self.handle);
            }
        }
    }

    pub fn worker(cmd_rx: Receiver<MidiCommand>, ev_tx: Sender<MidiEvent>) {
        let (raw_tx, raw_rx) = mpsc::channel::<RawRx>();
        let mut parser = MidiStreamParser::default();
        let mut in_slot: Option<InSlot> = None;
        let mut out_slot: Option<OutSlot> = None;
        let mut rx_count = 0u64;
        let mut tx_count = 0u64;
        let mut last_scan = Instant::now() - Duration::from_secs(10);
        let mut last_ping = Instant::now();
        let mut last_state_sent = Instant::now() - Duration::from_secs(1);
        let mut latest_state: Option<DesktopState> = None;
        let mut latest_info: Option<InfoResponse> = None;
        let mut ping_seq = 1u32;

        let mut emit_summary = |ins: &[(usize, String)],
                                outs: &[(usize, String)],
                                active: Option<&str>,
                                rx_c: u64,
                                tx_c: u64| {
            let note = if ins.is_empty() && outs.is_empty() {
                Some("No USB MIDI device detected yet".to_string())
            } else if active.is_some() {
                Some("Listening for MIDI CC, Note, or Soundy SysEx".to_string())
            } else {
                None
            };
            let _ = ev_tx.send(MidiEvent::Status(MidiStatusSummary {
                inputs: ins.iter().map(|(_, n)| n.clone()).collect(),
                outputs: outs.iter().map(|(_, n)| n.clone()).collect(),
                active_device: active.map(str::to_string),
                rx_count: rx_c,
                tx_count: tx_c,
                note,
            }));
        };

        let mut ins = Vec::new();
        let mut outs = Vec::new();

        loop {
            let mut scan_now = last_scan.elapsed() >= Duration::from_secs(3);
            let mut dirty = false;

            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    MidiCommand::Shutdown => return,
                    MidiCommand::Scan => scan_now = true,
                    MidiCommand::SendInfo(info) => latest_info = Some(info),
                    MidiCommand::SendState(state) => latest_state = Some(state),
                }
            }

            if scan_now {
                last_scan = Instant::now();
                let next_ins = list_inputs();
                let next_outs = list_outputs();
                if next_ins != ins || next_outs != outs {
                    ins = next_ins;
                    outs = next_outs;
                    in_slot = None;
                    out_slot = None;
                    if let Some((idx, name)) = ins.iter().max_by_key(|(_, n)| port_score(n)).cloned()
                    {
                        in_slot = InSlot::open(idx, name, raw_tx.clone());
                    }
                    if let Some((idx, name)) =
                        outs.iter().max_by_key(|(_, n)| port_score(n)).cloned()
                    {
                        out_slot = OutSlot::open(idx, name);
                    }
                    dirty = true;
                } else if !ins.is_empty() || !outs.is_empty() {
                    emit_summary(
                        &ins,
                        &outs,
                        in_slot.as_ref().map(|s| s.name.as_str()),
                        rx_count,
                        tx_count,
                    );
                } else {
                    emit_summary(&[], &[], None, rx_count, tx_count);
                }
            }

            while let Ok(raw) = raw_rx.try_recv() {
                let packets = match raw {
                    RawRx::Short(bytes) => parser.push_bytes(&bytes),
                    RawRx::SysEx { idx, bytes } => {
                        let pkts = parser.push_bytes(&bytes);
                        if let Some(slot) = &mut in_slot {
                            slot.requeue_buffer(idx);
                        }
                        pkts
                    }
                };
                for pkt in packets {
                    rx_count += 1;
                    dirty = true;
                    match &pkt {
                        MidiPacket::Ping(seq) => {
                            if let Some(out) = &out_slot {
                                if out.send_sysex(encode_pong_sysex(*seq)) {
                                    tx_count += 1;
                                }
                            }
                            if let Some(info) = &latest_info {
                                if let (Some(out), Some(bytes)) =
                                    (&out_slot, encode_info_sysex(info))
                                {
                                    if out.send_sysex(bytes) {
                                        tx_count += 1;
                                    }
                                }
                            }
                        }
                        _ => {
                            let _ = ev_tx.send(MidiEvent::Packet(pkt));
                        }
                    }
                }
            }

            if let Some(out) = &out_slot {
                if let Some(state) = latest_state.take() {
                    if last_state_sent.elapsed() >= Duration::from_millis(120) {
                        if let Some(bytes) = encode_state_sysex(&state) {
                            if out.send_sysex(bytes) {
                                tx_count += 1;
                                last_state_sent = Instant::now();
                            }
                        }
                    }
                }
                if last_ping.elapsed() >= Duration::from_secs(4) {
                    last_ping = Instant::now();
                    if out.send_sysex(encode_ping_sysex(ping_seq)) {
                        tx_count += 1;
                        ping_seq = ping_seq.wrapping_add(1).max(1);
                    }
                }
            } else {
                latest_state = None;
            }

            if dirty {
                emit_summary(
                    &ins,
                    &outs,
                    in_slot.as_ref().map(|s| s.name.as_str()),
                    rx_count,
                    tx_count,
                );
            }

            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
