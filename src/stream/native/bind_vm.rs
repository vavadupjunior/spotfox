#![allow(dead_code, unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all, dangerous_implicit_autorefs)]
use super::mem::*;
use super::bind_handlers_gen::*;
pub use super::snippet_vm::{bind_rng_zero, bind_snippet};

const BIND_BLOCK_SIZE: u64 = 0x4000;
const BIND_P4_OFF: u64 = 0x1800;
const BIND_CTX_OFF: u64 = 0x1600;
const BIND_OUT_OFF: u64 = 0x3000;

/// Constant tables copied to workspace offsets +0x400 and +0x500 when the
/// 0x10760-byte arena is first initialized (see `legacy_init_workspace`).
const BIND_WS_INIT_400: [u8; 0x100] = [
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

const BIND_WS_INIT_500: [u8; 0x74] = [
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

struct TlsRestore {
    mem: *mut Mem,
    prev: u64,
}
impl Drop for TlsRestore {
    fn drop(&mut self) {
        unsafe { (*self.mem).tls_bind_ctx = self.prev; }
    }
}

/// Runs the bind VM state machine until a handler returns state 0x20016.
/// `desc` holds the initial words written at p4+0,4,8,...; `stack5` is the
/// initial 32-bit context value, `stack6` a control anchor pointer or 0.
/// While running, `tls_bind_ctx` points to `{stack5 @ +0, stack6 @ +8}` so
/// nested legacy wrappers can read the current `stack5` (the `putctx`
/// snippet opcode may change it) and compute their offsets from it.
pub unsafe fn bind_exec(mem: *mut Mem, base: u64, mode: u32, magic: u32,
                        desc: &[u32], stack5: u64, stack6: u64) -> u64 {
    let block = (*mem).bind_push(BIND_BLOCK_SIZE);
    let p4 = block + BIND_P4_OFF;
    let ctx = block + BIND_CTX_OFF;
    let out_ptr = block + BIND_OUT_OFF;
    for (i, v) in desc.iter().enumerate() {
        m_st32(mem, p4 + 4 * i as u64, *v);
    }
    m_st32(mem, ctx, stack5 as u32);
    m_st64(mem, ctx + 8, stack6);
    let prev_tls = (*mem).tls_bind_ctx;
    (*mem).tls_bind_ctx = ctx;
    let _tls_guard = TlsRestore { mem, prev: prev_tls };

    let mut cur_u: u64 = ((magic as u64) << 32) | (mode as u64);
    let mut cur_p4: u64 = p4;
    let trace = std::env::var_os("BIND_TRACE").is_some();
    let p4_ref = p4;
    let mut step_i = 0usize;
    let final_u = loop {
        let hidx = ((cur_u >> 16) & 0xffff) as u32;
        if trace {
            eprintln!("BSTEP {} {} {} {} {}", step_i, hidx, cur_u & 0xffff, (cur_u >> 32) as u32, (cur_p4 as i64 - p4_ref as i64));
            step_i += 1;
            if step_i > 20000 { panic!("bind trace too long"); }
        }
        let ret = match hidx {
            0 => h_4c82a0(mem, out_ptr, base, cur_u, cur_p4, ctx),
            1 => h_4c937c(mem, out_ptr, base, cur_u, cur_p4, ctx),
            2 => h_4cb818(mem, out_ptr, base, cur_u, cur_p4, ctx),
            3 => h_4cdd20(mem, out_ptr, base, cur_u, cur_p4, ctx),
            4 => h_4d0988(mem, out_ptr, base, cur_u, cur_p4, ctx),
            5 => h_4d32d0(mem, out_ptr, base, cur_u, cur_p4, ctx),
            _ => panic!("bind: invalid handler idx {}", hidx),
        };
        let ret_ptr = if ret == 0 { out_ptr } else { ret };
        let next_u = m_ld64(mem, ret_ptr);
        let next_p4 = m_ld64(mem, ret_ptr + 8);
        if (next_u as u32) == 0x20016 {
            break next_u;
        }
        cur_u = next_u;
        cur_p4 = next_p4;
    };
    (*mem).bind_pop(block);
    final_u
}

/// Legacy wrapper reached through vtable 4 slot 14 (mode 0x1c).
pub unsafe fn legacy_4c4164(mem: *mut Mem, param1: u64, param2: u64, param3: u64) -> u64 {
    legacy_common(mem, param1, param2, param3, 0x1c, 0x98144cb5, 0x50)
}
/// Legacy wrapper reached through vtable 2 slot 26 (mode 0x18).
pub unsafe fn legacy_4c4804(mem: *mut Mem, param1: u64, param2: u64, param3: u64) -> u64 {
    legacy_common(mem, param1, param2, param3, 0x18, 0x09cd1b67, 0x30)
}
/// Legacy wrapper reached through vtable 4 slot 28 (mode 0x19).
pub unsafe fn legacy_4c4a18(mem: *mut Mem, param1: u64, param2: u64, param3: u64) -> u64 {
    legacy_common(mem, param1, param2, param3, 0x19, 0xe3a6d230, 0x50)
}

/// One-time arena initialization: zero 0x10760 bytes, then copy the two
/// constant tables to +0x400 and +0x500.
unsafe fn legacy_init_workspace(mem: *mut Mem, ws_base: u64) {
    for i in 0..0x10760u64 {
        (*mem).bytes[(ws_base + i) as usize] = 0;
    }
    for (i, b) in BIND_WS_INIT_400.iter().enumerate() {
        (*mem).bytes[(ws_base + 0x400) as usize + i] = *b;
    }
    for (i, b) in BIND_WS_INIT_500.iter().enumerate() {
        (*mem).bytes[(ws_base + 0x500) as usize + i] = *b;
    }
}

/// Returns -1 for a nested call (a bind context is active); otherwise
/// reserves the first free workspace slot among 0..3.
unsafe fn legacy_alloc_slot(mem: *mut Mem, ws_base: u64) -> i32 {
    if (*mem).tls_bind_ctx != 0 {
        return -1;
    }
    if m_ld32(mem, ws_base + 0x400) == 0 {
        legacy_init_workspace(mem, ws_base);
    }
    let mask = (*mem).bind_slot_mask;
    for i in 0..4u32 {
        let bit = 1u32 << i;
        if (mask & bit) == 0 {
            (*mem).bind_slot_mask = mask | bit;
            return i as i32;
        }
    }
    // Single-threaded model: nothing else can release a slot, so waiting
    // would deadlock. Fail loudly instead.
    panic!("bind workspace: all 4 slots busy");
}

unsafe fn legacy_free_slot(mem: *mut Mem, slot: i32) {
    if slot >= 0 {
        (*mem).bind_slot_mask &= !(1u32 << ((slot as u32) & 0x1f));
    }
}

unsafe fn legacy_common(mem: *mut Mem, param1: u64, param2: u64, param3: u64,
                        mode: u32, magic: u32, sbox_ctrl_off: u64) -> u64 {
    let base = WORKSPACE_BASE;
    // Read the 16-byte input and the S-box pointer before allocating a slot:
    // the allocation may zero-initialize the arena they could live in.
    let mut input = [0u8; 16];
    for i in 0..16usize {
        input[i] = (*mem).bytes[(param3 as usize) + i];
    }
    let sbox_src = m_ld64(mem, param1.wrapping_sub(sbox_ctrl_off));

    // Workspace top: the active context's stack5 for a nested call,
    // otherwise 0x10760 - slot * 0x4000.
    let slot = legacy_alloc_slot(mem, base);
    let i_var4: u32 = if slot < 0 {
        let ctx_ptr = (*mem).tls_bind_ctx;
        m_ld32(mem, ctx_ptr)
    } else {
        0x10760u32.wrapping_sub((slot as u32).wrapping_mul(0x4000))
    };

    let in_off = i_var4.wrapping_sub(0x20);
    let out_off = i_var4.wrapping_sub(0x10);
    let sbox_rel = i_var4.wrapping_sub(0xc20);

    for (i, b) in input.iter().enumerate() {
        (*mem).bytes[(base + in_off as u64) as usize + i] = *b;
    }
    m_memcpy(mem, base + sbox_rel as u64, sbox_src, 0xc00);

    // stack5 is the S-box offset itself; stack6 is 0.
    let desc = [out_off, in_off, sbox_rel, 0x16u32];
    bind_exec(mem, base, mode, magic, &desc, sbox_rel as u64, 0);

    m_memcpy(mem, param2, base + out_off as u64, 16);
    legacy_free_slot(mem, slot);
    param2
}
