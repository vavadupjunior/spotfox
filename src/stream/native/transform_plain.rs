#![allow(dead_code, unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all, dangerous_implicit_autorefs)]
//! "Plain" step of the key transform: takes the four phase A words, replays the
//! pre-state vtable call chain, runs the exception-driven state machine
//! (states 0..6), then prepares and runs the final bind that yields `out28`.
//!
//! Exceptions are emulated without unwinding: a throw sets
//! [`Mem::throw_valid`]/[`Mem::throw_payload`], and each throwing target maps
//! to one catch clause, which selects the next state.
//!
//! Virtual calls go through the vbtable (`VBTABLE` = [0, 0x18, 0x28, ...]):
//!   vbtable field +0x04 -> subobject +0x18 -> VTABLE_TARGETS[0]
//!   ...
//!   vbtable field +0x20 -> subobject +0x88 -> VTABLE_TARGETS[7]

use super::mem::{
    Mem, m_exception_object, m_frame_pop, m_frame_push, m_ld32, m_ld64, m_memcpy,
    m_st32, m_st64, m_throw_from_exception, ANCHOR_BASE, WORKSPACE_BASE,
};
use super::vtable_gen::dispatch_vid;
use core::fmt;

// Final bind parameters and vtable targets

/// Size of the bind workspace arena.
pub const BIND_WORKSPACE_SIZE: u32 = 0x10760;
/// Stride between the four 16 KiB bind workspace slots.
pub const BIND_SLOT_STRIDE: u32 = 0x4000;
pub const BIND_SLOT_COUNT: u32 = 4;
pub const BIND_MODE: u32 = 0x13;
pub const BIND_MAGIC: u32 = 0x9b6f2834;

/// Throwing vtable target (vbtable field +0x14, slot 0xE8), caught by clause 0.
pub const FID_4DEC40: u64 = 0x4dec40;
/// Throwing vtable target (vbtable field +0x14, slot 0xD8), caught by clause 1.
pub const FID_4DED0C: u64 = 0x4ded0c;
/// Throwing vtable target (vbtable field +0x1C, slot 0xF0), caught by clause 2.
pub const FID_4DED54: u64 = 0x4ded54;
/// Throwing vtable target (vbtable field +0x14, slot 0xB8), caught by clause 3.
pub const FID_4DEDE0: u64 = 0x4dede0;
/// Throwing vtable target (vbtable field +0x04, slot 0xF8), caught by clause 4.
pub const FID_4DF068: u64 = 0x4df068;
/// Throwing vtable target (vbtable field +0x04, slot 0xC8), caught by clause 5.
pub const FID_4DF244: u64 = 0x4df244;
/// Non-throwing state-6 target (vbtable field +0x18, slot 0xD0).
pub const FID_4DF288: u64 = 0x4df288;

/// Constant tables copied into the bind workspace at +0x400 (0x100 bytes)
/// and +0x500 (0x74 bytes) on first use.
const WS_INIT_400: [u8; 0x100] = [
    0x20, 0x00, 0x00, 0x00, 0x1c, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00,
    0x14, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00,
    0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00,
    0x05, 0x00, 0x00, 0x00, 0xf8, 0xff, 0xff, 0xff, 0xf8, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
    0xf4, 0xff, 0xff, 0xff, 0xf4, 0xff, 0xff, 0xff, 0xf4, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00,
    0x0a, 0x00, 0x00, 0x00, 0xf0, 0xff, 0xff, 0xff, 0xf0, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
    0xec, 0xff, 0xff, 0xff, 0xec, 0xff, 0xff, 0xff, 0xec, 0xff, 0xff, 0xff,
    0xec, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0x0b, 0x00, 0x00, 0x00,
    0x0c, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x00, 0x00, 0x0e, 0x00, 0x00, 0x00,
    0xe8, 0xff, 0xff, 0xff, 0xe8, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00,
    0x06, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0xe4, 0xff, 0xff, 0xff,
    0xe4, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00,
    0x07, 0x00, 0x00, 0x00, 0xe0, 0xff, 0xff, 0xff, 0xe0, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x28, 0x14, 0x97, 0xcb, 0xa8, 0x97, 0x50, 0x25, 0xc8, 0xf4, 0x68, 0x0d,
    0xe8, 0x74, 0x79, 0xdc,
];

const WS_INIT_500: [u8; 0x74] = [
    0x05, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x0f, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00,
    0x11, 0x00, 0x00, 0x00, 0x58, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00,
];


/// Input of the plain step, produced by phase A.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhaseAState {
    /// The four phase A output words, in order.
    pub words: [u32; 4],
    /// 16-byte init string (`cipher::INIT_STRING`).
    pub init_string: [u8; 16],
    /// Base of the ctrl object: first qword is the vbtable pointer, +8 the
    /// S-box pointer. `ANCHOR_BASE` in `Mem`.
    pub ctrl_base: u64,
}

impl PhaseAState {
    /// Build a state with the default `Mem` anchor (`ANCHOR_BASE`).
    pub fn new(words: [u32; 4], init_string: [u8; 16]) -> Self {
        PhaseAState { words, init_string, ctrl_base: ANCHOR_BASE }
    }
}

/// One visit of the state dispatcher, for comparison with reference traces.
/// `counter` is the frame word at +0x40, `vec_1a0` the frame vector at +0x1A0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainStateVisit {
    pub state: u32,
    pub counter: u32,
    pub regs: [u32; 4],
    pub vec_1a0: [u32; 4],
}

/// Everything needed to run the final bind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainBindEntry {
    /// Absolute base address of the bind workspace in `Mem`.
    pub workspace_base: u64,
    /// Workspace slot (0..3); always 0 here.
    pub slot: u32,
    /// Workspace offsets `[sbox, decrypt_top, out28, init_string, 0x16]`.
    pub desc: [u32; 5],
    /// Absolute address of the descriptor in the simulated frame (`fp+0x1B0`).
    pub desc_addr: u64,
    pub mode: u32,
    pub magic: u32,
    /// Initial bind context value: the init string offset (`desc[3]`, 0xFB24 for slot 0).
    pub stack5: u64,
    /// Ctrl base.
    pub stack6: u64,
    /// Destination of the 28-byte result; 0 means do not copy.
    pub out_addr: u64,
    /// Absolute address of the 28-byte output inside the workspace (`ws+desc[2]`).
    pub out_ws_addr: u64,
    /// Result of the state-6 call (`FID_4DF288`), also copied to workspace `desc[1]`.
    pub decrypt_top: [u32; 4],
}

/// Result of the full plain step including the final bind execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainResult {
    /// 28-byte transform output (also copied to `out_addr` when nonzero).
    pub out28: [u8; 28],
    /// State-6 output, passed to the bind as `desc[1]`.
    pub decrypt_top: [u32; 4],
    pub bind: PlainBindEntry,
    /// Final `u` word returned by `bind_exec` (low 32 bits == 0x20016).
    pub bind_final_u: u64,
}

/// Errors that can only occur on an unexpected exception/non-exception path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlainError {
    /// A call outside a try-covered state body raised an exception.
    UncaughtThrow { site: &'static str, fid: u64, payload: [u32; 4] },
    /// A state 0..5 call returned instead of throwing; no output can be produced.
    UnexpectedReturn { site: &'static str, state: u32, fid: u64 },
    /// A state body threw from a target with no matching catch clause.
    UnknownThrower { site: &'static str, fid: u64, payload: [u32; 4] },
    /// The state-6 call threw.
    UnexpectedThrow { site: &'static str, fid: u64, payload: [u32; 4] },
    /// State dispatch reached an invalid state index.
    InvalidState(u32),
}

impl fmt::Display for PlainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlainError::UncaughtThrow { site, fid, payload } => write!(
                f, "uncaught exception at {site} from fid {fid:#x}, payload {payload:08x?}"
            ),
            PlainError::UnexpectedReturn { site, state, fid } => write!(
                f, "state {state} call at {site} (fid {fid:#x}) returned instead of throwing"
            ),
            PlainError::UnknownThrower { site, fid, payload } => write!(
                f, "unknown thrower at {site} fid {fid:#x}, payload {payload:08x?}"
            ),
            PlainError::UnexpectedThrow { site, fid, payload } => write!(
                f, "state-6 call at {site} (fid {fid:#x}) threw unexpectedly: {payload:08x?}"
            ),
            PlainError::InvalidState(s) => write!(f, "invalid state {s}"),
        }
    }
}

impl std::error::Error for PlainError {}

#[inline]
unsafe fn vload(mem: *const Mem, addr: u64) -> [u32; 4] {
    [
        m_ld32(mem, addr),
        m_ld32(mem, addr + 4),
        m_ld32(mem, addr + 8),
        m_ld32(mem, addr + 12),
    ]
}

#[inline]
unsafe fn vstore(mem: *mut Mem, addr: u64, v: [u32; 4]) {
    m_st32(mem, addr, v[0]);
    m_st32(mem, addr + 4, v[1]);
    m_st32(mem, addr + 8, v[2]);
    m_st32(mem, addr + 12, v[3]);
}

#[derive(Clone, Copy, Debug)]
struct VCall {
    fid: u64,
    ret: u64,
    thrown: Option<[u32; 4]>,
}

/// One virtual call through the vbtable:
///   vbt = [ctrl_base]; off = (i32)[vbt + vbt_field_off]; sub = ctrl_base + off;
///   vt = [sub]; fid = [vt + slot*8]; call fid(sub, arg_rdx, arg_r8).
#[inline]
unsafe fn vcall(
    mem: *mut Mem,
    ctrl_base: u64,
    vbt_field_off: u32,
    slot: u32,
    arg_rdx: u64,
    arg_r8: u64,
) -> VCall {
    let vbt = m_ld64(mem, ctrl_base);
    let rel = m_ld32(mem, vbt + vbt_field_off as u64) as i32 as i64;
    let sub = ctrl_base.wrapping_add(rel as u64);
    let vt = m_ld64(mem, sub);
    let fid = m_ld64(mem, vt + (slot as u64) * 8);
    (*mem).throw_valid = false;
    // The generated f_4dede0/f_4df068 are wrong (see the corrected copies
    // below); vtable_gen.rs stays untouched, so route these two fids here.
    let ret = match fid {
        FID_4DEDE0 => alt_f_4dede0(mem, sub, arg_rdx, arg_r8),
        FID_4DF068 => alt_f_4df068(mem, sub, arg_rdx, arg_r8),
        _ => dispatch_vid(mem, fid, sub, arg_rdx, arg_r8),
    };
    let thrown = if (*mem).throw_valid {
        let payload = (*mem).throw_payload;
        (*mem).throw_valid = false;
        Some(payload)
    } else {
        None
    };
    VCall { fid, ret, thrown }
}

/// Stores `input` at `in_addr`, calls the vtable slot and returns the 16 bytes
/// behind the returned pointer. Any throw is an error: the pre-state calls run
/// outside the try block.
unsafe fn pre_call(
    mem: *mut Mem,
    ctrl: u64,
    site: &'static str,
    vbt_field_off: u32,
    slot: u32,
    out_addr: u64,
    in_addr: u64,
    input: [u32; 4],
) -> Result<[u32; 4], PlainError> {
    vstore(mem, in_addr, input);
    let c = vcall(mem, ctrl, vbt_field_off, slot, out_addr, in_addr);
    if let Some(payload) = c.thrown {
        return Err(PlainError::UncaughtThrow { site, fid: c.fid, payload });
    }
    Ok(vload(mem, c.ret))
}

// Corrected copies of two generated vtable targets.
//
// The generator emits the 4-dword buffer constructor as
// `m_exception_object(...); 0u64`, dropping the returned buffer pointer. In
// f_4dede0 and f_4df068 that pointer feeds the nested dispatcher state, which
// the generated code therefore reads from address 0. These copies keep the
// generated arithmetic and only use the real local buffer (fp+0x30, fp+0x48,
// fp+0x58), so the nested call sees the [v0, v1, v2, const] vector.
unsafe fn alt_f_4dede0(mem: *mut Mem, a0: u64, a1: u64, a2: u64) -> u64 {
    let fp = m_frame_push(mem, 64u64);
    let r = alt_f_4dede0_impl(mem, fp, a0, a1, a2);
    m_frame_pop(mem, fp);
    r
}
unsafe fn alt_f_4dede0_impl(mem: *mut Mem, fp: u64, a0: u64, a1: u64, a2: u64) -> u64 {
    let mut param_1: i64 = a0 as i64;
    let mut param_2: u64 = a1 as u64;
    let mut param_3: u64 = a2;
    m_st32(mem, fp.wrapping_add(24), (((((((((((((m_ld32(mem, param_3) as u32)) as u32)).wrapping_shr((((25i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, param_3) as u32)) as u32)).wrapping_shl((((7i32) as u32)) as u32)) as u32))) as u32) ^ (((m_ld32(mem, (param_3).wrapping_add(((((3i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(28), ((((((((((m_ld32(mem, (param_3).wrapping_add(((((2i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)).wrapping_sub((((((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_shr((((10i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_shl((((22i32) as u32)) as u32)) as u32))) as u32))) as u32)).wrapping_sub((((((((((m_ld32(mem, param_3) as u32)) as u32)).wrapping_shr((((15i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, param_3) as u32)) as u32)).wrapping_shl((((17i32) as u32)) as u32)) as u32))) as u32))) as i32)) as u32);
    param_1 = ((((((m_ld32(mem, ((((((m_ld64(mem, (((((param_1) as i64)).wrapping_add((((((88i32) as i32)).wrapping_neg()) as i64))) as u64)) as i64)) as i64)).wrapping_add(((8i32) as i64))) as u64)) as i32)) as i64)).wrapping_add(((param_1) as i64))) as i64);
    m_st64(mem, fp.wrapping_add(0), ((m_ld64(mem, ((((((m_ld64(mem, (((((param_1) as i64)).wrapping_add((((((88i32) as i32)).wrapping_neg()) as i64))) as u64)) as i64)) as i64)).wrapping_add(((144i32) as i64))) as u64)) as u64)) as u64);
    m_exception_object(mem, (fp.wrapping_add(48)) as u32 as u64, ((m_ld32(mem, fp.wrapping_add(28)) as i32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32 as u32, ((m_ld32(mem, param_3) as u32)) as u32 as u32, (4223535784u32) as u32 as u32);
    m_st32(mem, fp.wrapping_add(32), ((((m_ld32(mem, (fp.wrapping_add(48))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(36), ((((m_ld32(mem, ((fp.wrapping_add(48))).wrapping_add(((((1i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(40), ((((m_ld32(mem, ((fp.wrapping_add(48))).wrapping_add(((((2i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(44), ((((m_ld32(mem, ((fp.wrapping_add(48))).wrapping_add(((((3i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(8), (((dispatch_vid(mem, (m_ld64(mem, fp.wrapping_add(0)) as u64), ((((param_1) as i64)).wrapping_add((((((88i32) as i32)).wrapping_neg()) as i64)) as u64), (((((m_ld32(mem, fp.wrapping_add(28)) as i32)) as i32)).wrapping_add(((1656687376i32) as i32)) as i32 as u32 as u64), (fp.wrapping_add(32) as u64))) as u64 as u32)) as u32);
    m_st32(mem, fp.wrapping_add(8), (((((((m_ld32(mem, fp.wrapping_add(8)) as u32)) as u32) ^ (((m_ld32(mem, (param_3).wrapping_add(((((1i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32))) as u32)) as u32);
    let _ = { m_exception_object(mem, (fp.wrapping_add(32)) as u32 as u64, (((((((((((m_ld32(mem, fp.wrapping_add(8)) as u32)) as u32)).wrapping_shr((((6i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(8)) as u32)) as u32)).wrapping_shl((((26i32) as u32)) as u32)) as u32))) as u32)).wrapping_add((((m_ld32(mem, param_3) as u32)) as u32))) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(8)) as u32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(28)) as i32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32 as u32); 0u64 };
    let _ = { m_throw_from_exception(mem, (fp.wrapping_add(32) as u64)); 0u64 };
    return 0u64;
}

unsafe fn alt_f_4df068(mem: *mut Mem, a0: u64, a1: u64, a2: u64) -> u64 {
    let fp = m_frame_push(mem, 112u64);
    let r = alt_f_4df068_impl(mem, fp, a0, a1, a2);
    m_frame_pop(mem, fp);
    r
}
unsafe fn alt_f_4df068_impl(mem: *mut Mem, fp: u64, a0: u64, a1: u64, a2: u64) -> u64 {
    let mut param_1: i64 = a0 as i64;
    let mut param_2: u64 = a1 as u64;
    let mut param_3: u64 = a2;
    m_st32(mem, fp.wrapping_add(48), ((((m_ld32(mem, param_3) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(52), ((((m_ld32(mem, (param_3).wrapping_add(((((2i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(28), ((((m_ld32(mem, (param_3).wrapping_add(((((1i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st64(mem, fp.wrapping_add(32), ((((((m_ld32(mem, ((((((m_ld64(mem, (((((param_1) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as u64)) as i64)) as i64)).wrapping_add(((8i32) as i64))) as u64)) as i32)) as i64)) as i64)) as u64);
    m_st64(mem, fp.wrapping_add(0), ((m_ld64(mem, ((((((m_ld64(mem, (((((((((m_ld64(mem, fp.wrapping_add(32)) as i64)) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as i64)).wrapping_add(((param_1) as i64))) as u64)) as i64)) as i64)).wrapping_add(((144i32) as i64))) as u64)) as u64)) as u64);
    m_exception_object(mem, (fp.wrapping_add(72)) as u32 as u64, ((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32 as u32, (3841888908u32) as u32 as u32);
    m_st32(mem, fp.wrapping_add(56), ((((m_ld32(mem, (fp.wrapping_add(72))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(60), ((((m_ld32(mem, ((fp.wrapping_add(72))).wrapping_add(((((1i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(64), ((((m_ld32(mem, ((fp.wrapping_add(72))).wrapping_add(((((2i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(68), ((((m_ld32(mem, ((fp.wrapping_add(72))).wrapping_add(((((3i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(8), (((dispatch_vid(mem, (m_ld64(mem, fp.wrapping_add(0)) as u64), (((((((param_1) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as i64)).wrapping_add((((m_ld64(mem, fp.wrapping_add(32)) as i64)) as i64)) as u64), (((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_add(((2235085371u32) as u32)) as u32 as u32 as u64), (fp.wrapping_add(56) as u64))) as u64 as i32)) as u32);
    m_st32(mem, fp.wrapping_add(24), (((((((m_ld32(mem, (param_3).wrapping_add(((((3i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(8)) as i32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(52), (((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_sub((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(40), ((((((((((((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_shr((((9i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_mul(((8388608i32) as u32))) as u32))) as u32)).wrapping_add((((((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_shr((((26i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_mul(((64i32) as u32))) as u32))) as u32))) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(48), (((((((((((((((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_shr((((25i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_mul(((128i32) as u32))) as u32))) as u32)).wrapping_add(((18185i32) as u32))) as u32) ^ ((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_sub(((19557i32) as u32))) as u32))) as u32) ^ (((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(24), (((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_sub((((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shr((((2i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shl((((30i32) as u32)) as u32)) as u32))) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(28), ((((((((((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shr((((20i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shl((((12i32) as u32)) as u32)) as u32))) as u32)).wrapping_add((((((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_shr((((8i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_mul(((16777216i32) as u32))) as u32))) as u32))) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(40), (((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_sub((((((((((((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_shr((((4i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_mul(((268435456i32) as u32))) as u32))) as u32)).wrapping_sub(((5950i32) as u32))) as u32) ^ ((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_add(((28075i32) as u32))) as u32))) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(48), (((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_sub((((((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_shr((((15i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_mul(((131072i32) as u32))) as u32))) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(24), (((((((((((((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shr((((26i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_mul(((64i32) as u32))) as u32))) as u32)).wrapping_add(((6506i32) as u32))) as u32) ^ ((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_add(((15275i32) as u32))) as u32))) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32))) as u32)) as u32);
    m_st64(mem, fp.wrapping_add(32), ((((((m_ld32(mem, ((((((m_ld64(mem, (((((param_1) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as u64)) as i64)) as i64)).wrapping_add(((8i32) as i64))) as u64)) as i32)) as i64)) as i64)) as u64);
    m_st64(mem, fp.wrapping_add(0), ((m_ld64(mem, ((((((m_ld64(mem, (((((((((m_ld64(mem, fp.wrapping_add(32)) as i64)) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as i64)).wrapping_add(((param_1) as i64))) as u64)) as i64)) as i64)).wrapping_add(((144i32) as i64))) as u64)) as u64)) as u64);
    m_exception_object(mem, (fp.wrapping_add(88)) as u32 as u64, ((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32 as u32, (601663344i32) as u32 as u32);
    m_st32(mem, fp.wrapping_add(56), ((((m_ld32(mem, (fp.wrapping_add(88))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(60), ((((m_ld32(mem, ((fp.wrapping_add(88))).wrapping_add(((((1i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(64), ((((m_ld32(mem, ((fp.wrapping_add(88))).wrapping_add(((((2i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(68), ((((m_ld32(mem, ((fp.wrapping_add(88))).wrapping_add(((((3i32) as i32 as i64) as u64)).wrapping_mul(4u64))) as u32)) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(52), (((dispatch_vid(mem, (m_ld64(mem, fp.wrapping_add(0)) as u64), (((((((param_1) as i64)).wrapping_add((((((24i32) as i32)).wrapping_neg()) as i64))) as i64)).wrapping_add((((m_ld64(mem, fp.wrapping_add(32)) as i64)) as i64)) as u64), (((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_add(((2787958723u32) as u32)) as u32 as u32 as u64), (fp.wrapping_add(56) as u64))) as u64 as u32)) as u32);
    m_st32(mem, fp.wrapping_add(44), (((((((m_ld32(mem, fp.wrapping_add(40)) as u32)) as u32)).wrapping_sub(((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32) ^ (((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32))) as u32))) as i32)) as u32);
    m_st32(mem, fp.wrapping_add(24), ((((((((((((((((m_ld32(mem, fp.wrapping_add(44)) as i32)) as i32)).wrapping_mul(((2i32) as i32))) as i32)).wrapping_add(((2090472185i32) as i32))) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32))) as u32) ^ (((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(8), (((((((m_ld32(mem, (((((((((m_ld64(mem, (((((param_1) as i64)).wrapping_add((((((16i32) as i32)).wrapping_neg()) as i64))) as u64)) as i64)) as i64)).wrapping_add(((440i32) as i64))) as u64)).wrapping_add((((((((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32) & ((255i32) as u32))) as u64)) as u64)).wrapping_mul(((4i32) as u64))) as u64))) as u64)) as i32)) as u32)).wrapping_add(((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32) ^ (((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32))) as u32))) as i32)) as u32);
    m_st32(mem, fp.wrapping_add(52), (((((((m_ld32(mem, fp.wrapping_add(44)) as i32)) as i32)).wrapping_sub((((m_ld32(mem, fp.wrapping_add(8)) as i32)) as i32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(48), ((((((((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_add(((3276335341u32) as u32))) as u32) ^ (((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_add(((2090472185i32) as u32))) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(44)) as i32)) as u32))) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(24), (((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_sub((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(28), ((((((((((m_ld32(mem, fp.wrapping_add(8)) as i32)) as u32)).wrapping_sub((((((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_shr((((30i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32)).wrapping_mul(((4i32) as u32))) as u32))) as u32))) as u32)).wrapping_sub((((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shr((((16i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shl((((16i32) as u32)) as u32)) as u32))) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(52), (((((((((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_shr((((17i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_mul(((32768i32) as u32))) as u32))) as u32) ^ (((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(48), ((((((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32))) as u32) ^ (((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(24), (((((((((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shr((((11i32) as u32)) as u32)) as u32) | ((((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32)).wrapping_shl((((21i32) as u32)) as u32)) as u32))) as u32) ^ (((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32))) as u32)) as u32);
    m_st32(mem, fp.wrapping_add(44), (((((((m_ld32(mem, fp.wrapping_add(28)) as u32)) as u32)).wrapping_sub((((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32))) as i32)) as u32);
    m_st32(mem, fp.wrapping_add(8), (((((((m_ld32(mem, fp.wrapping_add(44)) as i32)) as u32)).wrapping_sub((((m_ld32(mem, fp.wrapping_add(48)) as u32)) as u32))) as i32)) as u32);
    let _ = { m_exception_object(mem, (fp.wrapping_add(56)) as u32 as u64, (((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(44)) as i32)) as u32))) as u32 as u32, (((((m_ld32(mem, fp.wrapping_add(8)) as i32)) as u32)).wrapping_add((((m_ld32(mem, fp.wrapping_add(52)) as u32)) as u32))) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(8)) as i32)) as u32 as u32, ((m_ld32(mem, fp.wrapping_add(24)) as u32)) as u32 as u32); 0u64 };
    let _ = { m_throw_from_exception(mem, (fp.wrapping_add(56) as u64)); 0u64 };
    return 0u64;
}


/// Catch clause (0..5) for a throwing target; each of the six throwers is
/// caught by exactly one clause.
#[inline]
pub fn catch_clause_for_thrower(fid: u64) -> Option<u32> {
    match fid {
        FID_4DEC40 => Some(0),
        FID_4DED0C => Some(1),
        FID_4DED54 => Some(2),
        FID_4DEDE0 => Some(3),
        FID_4DF068 => Some(4),
        FID_4DF244 => Some(5),
        _ => None,
    }
}

unsafe fn apply_catch_state(
    mem: *mut Mem,
    site: &'static str,
    state: u32,
    c: VCall,
) -> Result<(u32, [u32; 4]), PlainError> {
    match c.thrown {
        Some(payload) => match catch_clause_for_thrower(c.fid) {
            Some(clause) => Ok((clause + 1, payload)),
            None => Err(PlainError::UnknownThrower { site, fid: c.fid, payload }),
        },
        None => Err(PlainError::UnexpectedReturn { site, state, fid: c.fid }),
    }
}

/// Initializes the bind workspace on first use (zero fill, then the two
/// constant tables at +0x400/+0x500) and returns the slot. Always slot 0
/// (offsets from 0x10760): there is a single caller, so no rotation is needed.
unsafe fn alloc_workspace_slot(mem: *mut Mem, ws_base: u64) -> u32 {
    let initialized = m_ld32(mem, ws_base + 0x400) != 0;
    if !initialized {
        for i in 0..BIND_WORKSPACE_SIZE as u64 {
            (*mem).bytes[(ws_base + i) as usize] = 0;
        }
        for (i, b) in WS_INIT_400.iter().enumerate() {
            (*mem).bytes[(ws_base + 0x400) as usize + i] = *b;
        }
        for (i, b) in WS_INIT_500.iter().enumerate() {
            (*mem).bytes[(ws_base + 0x500) as usize + i] = *b;
        }
    }
    0
}

/// Runs everything before the final bind: the pre-state vtable call chain and
/// the exception-driven states 0..6. Leaves the workspace filled with the
/// S-box copy, decrypt-top vector, init string and the bind descriptor.
///
/// `visits` optionally records every state-dispatch visit. The 28-byte output
/// is not computed here: [`transform_plain_exec`] also runs the bind.
pub unsafe fn transform_plain_to_bind(
    mem: *mut Mem,
    input: &PhaseAState,
    out_addr: u64,
    visits: Option<&mut Vec<PlainStateVisit>>,
) -> Result<PlainBindEntry, PlainError> {
    let ctrl = input.ctrl_base;
    let ws_base = WORKSPACE_BASE;

    // Simulated 0x11C0-byte stack frame: every frame buffer below is an
    // offset from `fp`, with the layout the generated code expects.
    let fp = m_frame_push(mem, 0x11c0);
    m_st64(mem, fp + 0x60, ctrl);
    m_st64(mem, fp + 0xd0, ctrl);
    m_st64(mem, fp + 0xc8, out_addr);
    // Address of the S-box pointer slot (ctrl + 8), read back in state 6.
    m_st64(mem, fp + 0x70, ctrl.wrapping_add(8));
    // Init string copied into the frame; fp+0xc0 points to it.
    let init_addr = fp + 0x1c8;
    for (i, b) in input.init_string.iter().enumerate() {
        (*mem).bytes[(init_addr as usize) + i] = *b;
    }
    m_st64(mem, fp + 0xc0, init_addr);

    // Pre-state vtable call chain. Each loop repeats until its counter exceeds
    // a 3-bit field of the latest output words.
    let mut r15 = input.words[0];
    let mut r14 = input.words[1];
    let mut rbx = input.words[2];
    let mut rsi = input.words[3];

    let mut edi: u32 = 0;
    loop {
        let o = pre_call(
            mem, ctrl, "0x4C56A2", 0x18, 6, fp + 0x50, fp + 0x1a0,
            [r15, r14, rbx, rsi],
        )?;
        r15 = o[0];
        r14 = o[1];
        rbx = o[2];
        rsi = o[3];
        edi = edi.wrapping_add(1);
        if edi > ((r15 >> 13) & 7) {
            break;
        }
    }

    if ((r14 >> 29) & 1) != 0 {
        let o = pre_call(
            mem, ctrl, "0x4C56DB", 0x10, 21, fp + 0x50, fp + 0x1a0,
            [r14, r15, rbx, rsi],
        )?;
        r14 = o[0];
        r15 = o[1];
        rbx = o[2];
        rsi = o[3];
    }

    if (r15 & 2) != 0 {
        let o = pre_call(
            mem, ctrl, "0x4C574D", 0x4, 18, fp + 0x50, fp + 0x1a0,
            [r15, r14, rbx, rsi],
        )?;
        r15 = o[0];
        r14 = o[1];
        rbx = o[2];
        rsi = o[3];
    }

    let o = pre_call(
        mem, ctrl, "0x4C579F", 0x4, 26, fp + 0x50, fp + 0x1a0,
        [r14, r15, rbx, rsi],
    )?;
    let mut v = [o[0], o[1], o[2], o[3]];

    let mut ebx_l2: u32 = 0;
    loop {
        let o = pre_call(
            mem, ctrl, "0x4C57EE", 0x10, 32, fp + 0x50, fp + 0x1a0, v,
        )?;
        v = [o[0], o[1], o[2], o[3]];
        ebx_l2 = ebx_l2.wrapping_add(1);
        if ebx_l2 > ((v[0] >> 4) & 7) {
            break;
        }
    }

    // Words 0 and 1 are swapped on input and on output.
    let mut ebx_l3: u32 = 0;
    loop {
        let o = pre_call(
            mem, ctrl, "0x4C584C", 0x18, 1, fp + 0x50, fp + 0x1a0,
            [v[1], v[0], v[2], v[3]],
        )?;
        v = [o[1], o[0], o[2], o[3]];
        ebx_l3 = ebx_l3.wrapping_add(1);
        if ebx_l3 > ((v[1] >> 12) & 7) {
            break;
        }
    }

    let o = pre_call(mem, ctrl, "0x4C58A6", 0x20, 13, fp + 0x50, fp + 0x1a0, v)?;
    vstore(mem, fp + 0x1a0, o);
    let o = pre_call(mem, ctrl, "0x4C58E3", 0x8, 1, fp + 0x50, fp + 0x1a0, o)?;
    vstore(mem, fp + 0x1a0, o);
    let o = pre_call(mem, ctrl, "0x4C5928", 0x1c, 28, fp + 0x50, fp + 0x1a0, o)?;
    vstore(mem, fp + 0x1a0, o);
    let o = pre_call(mem, ctrl, "0x4C5970", 0x4, 1, fp + 0x50, fp + 0x1a0, o)?;
    v = [o[0], o[1], o[2], o[3]];

    let mut ebx_l4: u32 = 0;
    loop {
        let o = pre_call(
            mem, ctrl, "0x4C59C5", 0x1c, 26, fp + 0x50, fp + 0x1a0, v,
        )?;
        v = [o[0], o[1], o[2], o[3]];
        ebx_l4 = ebx_l4.wrapping_add(1);
        if ebx_l4 > ((v[0] >> 8) & 7) {
            break;
        }
    }

    // This loop counts in the frame word at fp+0x40, which states 2/3 reuse.
    // Words 0 and 1 are swapped on input and on output.
    m_st32(mem, fp + 0x40, 0);
    loop {
        let o = pre_call(
            mem, ctrl, "0x4C5A29", 0x10, 19, fp + 0x50, fp + 0x1a0,
            [v[1], v[0], v[2], v[3]],
        )?;
        v = [o[1], o[0], o[2], o[3]];
        let cnt = m_ld32(mem, fp + 0x40).wrapping_add(1);
        m_st32(mem, fp + 0x40, cnt);
        if cnt > ((v[1] >> 14) & 7) {
            break;
        }
    }

    let o = pre_call(mem, ctrl, "0x4C5A8E", 0x10, 4, fp + 0x50, fp + 0x1a0, v)?;
    vstore(mem, fp + 0x1a0, o);
    let o = pre_call(mem, ctrl, "0x4C5ACB", 0x8, 13, fp + 0x50, fp + 0x1a0, o)?;
    vstore(mem, fp + 0x1a0, o);
    let o = pre_call(mem, ctrl, "0x4C5B10", 0x10, 18, fp + 0x50, fp + 0x1a0, o)?;
    v = [o[1], o[0], o[2], o[3]];

    if (v[1] & 4) != 0 {
        let o = pre_call(
            mem, ctrl, "0x4C5B66", 0x20, 27, fp + 0x50, fp + 0x1a0,
            [v[1], v[0], v[2], v[3]],
        )?;
        v = [o[1], o[0], o[2], o[3]];
    }

    let mut state: u32 = 0;
    m_st32(mem, fp + 0x44, state);

    // State machine: states 0..5 always throw; the caught payload becomes `v`
    // and the next state is the catch clause + 1. State 6 ends the machine.
    let mut visits = visits;
    loop {
        if let Some(t) = visits.as_mut() {
            t.push(PlainStateVisit {
                state,
                counter: m_ld32(mem, fp + 0x40),
                regs: v,
                vec_1a0: vload(mem, fp + 0x1a0),
            });
        }
        match state {
            0 => {
                // Throws via FID_4DEC40.
                vstore(mem, fp + 0x1a0, v);
                let c = vcall(mem, ctrl, 0x14, 0xe8 / 8, fp + 0x138, fp + 0x1a0);
                let (ns, payload) = apply_catch_state(mem, "state0/0x4C5C35", 0, c)?;
                state = ns;
                v = payload;
            }
            1 => {
                // Throws via FID_4DED0C.
                vstore(mem, fp + 0x50, v);
                let c = vcall(mem, ctrl, 0x14, 0xd8 / 8, fp + 0x188, fp + 0x50);
                let (ns, payload) = apply_catch_state(mem, "state1/0x4C5F20", 1, c)?;
                state = ns;
                v = payload;
            }
            2 | 3 => {
                // State 2 resets the counter at fp+0x40, state 3 increments it.
                if state == 2 {
                    m_st32(mem, fp + 0x40, 0);
                } else {
                    let c = m_ld32(mem, fp + 0x40).wrapping_add(1);
                    m_st32(mem, fp + 0x40, c);
                }
                let cnt = m_ld32(mem, fp + 0x40);
                let threshold = (v[0] >> 3) & 7;
                if cnt <= threshold {
                    // Throws via FID_4DED54.
                    vstore(mem, fp + 0xa0, v);
                    let c = vcall(mem, ctrl, 0x1c, 0xf0 / 8, fp + 0x168, fp + 0xa0);
                    let (ns, payload) = apply_catch_state(
                        mem, "state2-3A/0x4C5EA9", state, c,
                    )?;
                    state = ns;
                    v = payload;
                } else {
                    // Throws via FID_4DEDE0; words 0 and 1 swapped on input.
                    vstore(mem, fp + 0xb0, [v[1], v[0], v[2], v[3]]);
                    let c = vcall(mem, ctrl, 0x14, 0xb8 / 8, fp + 0x178, fp + 0xb0);
                    let (ns, payload) = apply_catch_state(
                        mem, "state2-3B/0x4C5EEA", state, c,
                    )?;
                    state = ns;
                    v = payload;
                }
            }
            4 => {
                // Throws via FID_4DF068.
                vstore(mem, fp + 0x90, v);
                let c = vcall(mem, ctrl, 0x4, 0xf8 / 8, fp + 0x158, fp + 0x90);
                let (ns, payload) = apply_catch_state(mem, "state4/0x4C5E3E", 4, c)?;
                state = ns;
                v = payload;
            }
            5 => {
                // Throws via FID_4DF244.
                vstore(mem, fp + 0x80, v);
                let c = vcall(mem, ctrl, 0x4, 0xc8 / 8, fp + 0x148, fp + 0x80);
                let (ns, payload) = apply_catch_state(mem, "state5/0x4C5DF6", 5, c)?;
                state = ns;
                v = payload;
            }
            6 => {
                // FID_4DF288 returns the decrypt-top vector; then set up the bind.
                vstore(mem, fp + 0x1a0, v);
                let c = vcall(mem, ctrl, 0x18, 0xd0 / 8, fp + 0x138, fp + 0x1a0);
                if let Some(payload) = c.thrown {
                    return Err(PlainError::UnexpectedThrow {
                        site: "state6/0x4C5C7D",
                        fid: c.fid,
                        payload,
                    });
                }
                let dtop = vload(mem, c.ret);
                vstore(mem, fp + 0x1a0, dtop);

                let sbox_ptr_slot = m_ld64(mem, fp + 0x70);
                let sbox_ptr = m_ld64(mem, sbox_ptr_slot);

                let slot = alloc_workspace_slot(mem, ws_base);
                // Workspace offsets (values for slot 0 in the trailing comments).
                let base_off = BIND_WORKSPACE_SIZE
                    .wrapping_sub(slot.wrapping_mul(BIND_SLOT_STRIDE));
                let a = base_off.wrapping_sub(0xc00); // S-box copy (0xFB60)
                let b = base_off.wrapping_sub(0xc10); // decrypt-top vector (0xFB50)
                let cc = base_off.wrapping_sub(0xc2c); // 28-byte output (0xFB34)
                let d = base_off.wrapping_sub(0xc3c); // init string (0xFB24)

                m_memcpy(mem, ws_base + a as u64, sbox_ptr, 0xc00);
                m_memcpy(mem, ws_base + b as u64, fp + 0x1a0, 0x10);
                let init_ptr = m_ld64(mem, fp + 0xc0);
                m_memcpy(mem, ws_base + d as u64, init_ptr, 0x10);

                // Bind descriptor in the frame, then the two stack arguments
                // (stack5 = desc[3], stack6 = ctrl).
                let desc = [a, b, cc, d, 0x16u32];
                let desc_addr = fp + 0x1b0;
                for (i, dw) in desc.iter().enumerate() {
                    m_st32(mem, desc_addr + 4 * i as u64, *dw);
                }
                m_st32(mem, fp + 0x1c0, 0x16);
                m_st32(mem, fp + 0x20, d);
                m_st64(mem, fp + 0x28, ctrl);

                let entry = PlainBindEntry {
                    workspace_base: ws_base,
                    slot,
                    desc,
                    desc_addr,
                    mode: BIND_MODE,
                    magic: BIND_MAGIC,
                    stack5: d as u64,
                    stack6: ctrl,
                    out_addr,
                    out_ws_addr: ws_base + cc as u64,
                    decrypt_top: dtop,
                };
                m_frame_pop(mem, fp);
                return Ok(entry);
            }
            other => return Err(PlainError::InvalidState(other)),
        }
    }
}

/// Runs the full plain step, including the final bind and the copy of the
/// 28-byte result to `out_addr`.
pub unsafe fn transform_plain_exec(
    mem: *mut Mem,
    input: &PhaseAState,
    out_addr: u64,
) -> Result<PlainResult, PlainError> {
    transform_plain_impl(mem, input, out_addr, None)
}

/// Same as [`transform_plain_exec`], recording state-dispatch visits for
/// comparison with reference traces.
pub unsafe fn transform_plain_exec_traced(
    mem: *mut Mem,
    input: &PhaseAState,
    out_addr: u64,
    visits: &mut Vec<PlainStateVisit>,
) -> Result<PlainResult, PlainError> {
    transform_plain_impl(mem, input, out_addr, Some(visits))
}

unsafe fn transform_plain_impl(
    mem: *mut Mem,
    input: &PhaseAState,
    out_addr: u64,
    visits: Option<&mut Vec<PlainStateVisit>>,
) -> Result<PlainResult, PlainError> {
    let entry = transform_plain_to_bind(mem, input, out_addr, visits)?;

    let final_u = super::bind_vm::bind_exec(
        mem,
        entry.workspace_base,
        entry.mode,
        entry.magic,
        &entry.desc,
        entry.stack5,
        entry.stack6,
    );

    let mut out28 = [0u8; 28];
    let ws_out = entry.out_ws_addr;
    for (i, b) in out28.iter_mut().enumerate() {
        *b = (*mem).bytes[(ws_out as usize) + i];
    }
    if entry.out_addr != 0 {
        m_memcpy(mem, entry.out_addr, ws_out, 28);
    }
    Ok(PlainResult {
        out28,
        decrypt_top: entry.decrypt_top,
        bind: entry,
        bind_final_u: final_u,
    })
}
