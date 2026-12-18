// Flat memory model for the generated key transform code: every pointer in
// the generated code is a u64 offset into `Mem::bytes`.

pub const SBOX_BASE: u64 = 0x10_0000;
pub const SBOX_LEN: usize = 0xC00;
pub const VBTABLE_BASE: u64 = 0x20_0000;
pub const VTABLE_BASE: u64 = 0x21_0000;
pub const VTABLE_STRIDE: u64 = 0x200;
pub const ANCHOR_BASE: u64 = 0x22_0000;
pub const STACK_BASE: u64 = 0x40_0000;
pub const STACK_LIMIT: u64 = 0x60_0000;
pub const WORKSPACE_BASE: u64 = 0x60_0000;
pub const WORKSPACE_LIMIT: u64 = 0x70_0000;
pub const BIND_STACK_BASE: u64 = 0x70_0000;
pub const BIND_STACK_LIMIT: u64 = 0x100_0000;
pub const SCRATCH_BASE: u64 = 0x100_0000;

pub struct Mem {
    pub bytes: Vec<u8>,
    pub sp: u64,
    pub bind_sp: u64,
    pub last_ret: u64,
    pub throw_payload: [u32; 4],
    pub throw_valid: bool,
    /// Address of the active `bind_exec` context
    /// `{ stack5: u32 @ +0, stack6: u64 @ +8 }`, or 0 outside `bind_exec`.
    pub tls_bind_ctx: u64,
    /// Bitmask of workspace slots 0..3 in use by top-level (non-nested)
    /// legacy/bind callers.
    pub bind_slot_mask: u32,
}

impl Mem {
    pub fn new(sbox: &[u8; SBOX_LEN], vbtable: &[i32; 9],
               vtables: &[[u64; 34]; 8]) -> Self {
        let mut bytes = vec![0u8; 0x110_0000];
        bytes[SBOX_BASE as usize..SBOX_BASE as usize + SBOX_LEN]
            .copy_from_slice(sbox);
        for (i, v) in vbtable.iter().enumerate() {
            bytes[VBTABLE_BASE as usize + i * 4..][..4]
                .copy_from_slice(&v.to_le_bytes());
        }
        for (si, vt) in vtables.iter().enumerate() {
            let base = VTABLE_BASE + si as u64 * VTABLE_STRIDE;
            for (slot, fid) in vt.iter().enumerate() {
                let off = base as usize + slot * 8;
                bytes[off..off + 8].copy_from_slice(&fid.to_le_bytes());
            }
        }
        let anchor = ANCHOR_BASE as usize;
        bytes[anchor..anchor + 8].copy_from_slice(&VBTABLE_BASE.to_le_bytes());
        bytes[anchor + 8..anchor + 16]
            .copy_from_slice(&SBOX_BASE.to_le_bytes());
        for i in 0..8usize {
            let sub = anchor + 0x18 + 0x10 * i;
            let vt = VTABLE_BASE + i as u64 * VTABLE_STRIDE;
            bytes[sub..sub + 8].copy_from_slice(&vt.to_le_bytes());
        }
        Mem {
            bytes,
            sp: STACK_BASE,
            bind_sp: BIND_STACK_BASE,
            last_ret: 0,
            throw_payload: [0; 4],
            throw_valid: false,
            tls_bind_ctx: 0,
            bind_slot_mask: 0,
        }
    }

    #[inline]
    pub fn bind_push(&mut self, size: u64) -> u64 {
        let fp = self.bind_sp;
        let sz = (size + 0xff) & !0xff;
        assert!(fp + sz <= BIND_STACK_LIMIT, "bind stack exhausted");
        self.bytes[fp as usize..(fp + sz) as usize].fill(0);
        self.bind_sp = fp + sz;
        fp
    }
    #[inline]
    pub fn bind_pop(&mut self, fp: u64) { self.bind_sp = fp; }

    #[inline]
    pub fn frame_push(&mut self, size: u64) -> u64 {
        let fp = self.sp;
        let sz = (size + 7) & !7;
        assert!(fp + sz <= STACK_LIMIT, "native stack exhausted");
        self.bytes[fp as usize..(fp + sz) as usize].fill(0);
        self.sp = fp + sz;
        fp
    }
    #[inline]
    pub fn frame_pop(&mut self, fp: u64) { self.sp = fp; }

    #[inline] pub fn ld8(&self, a: u64) -> u8 { self.bytes[a as usize] }
    #[inline] pub fn ld16(&self, a: u64) -> u16 {
        u16::from_le_bytes(self.bytes[a as usize..a as usize + 2].try_into().unwrap())
    }
    #[inline] pub fn ld32(&self, a: u64) -> u32 {
        u32::from_le_bytes(self.bytes[a as usize..a as usize + 4].try_into().unwrap())
    }
    #[inline] pub fn ld64(&self, a: u64) -> u64 {
        u64::from_le_bytes(self.bytes[a as usize..a as usize + 8].try_into().unwrap())
    }
    #[inline] pub fn st8(&mut self, a: u64, v: u8) { self.bytes[a as usize] = v; }
    #[inline] pub fn st16(&mut self, a: u64, v: u16) {
        self.bytes[a as usize..a as usize + 2].copy_from_slice(&v.to_le_bytes());
    }
    #[inline] pub fn st32(&mut self, a: u64, v: u32) {
        self.bytes[a as usize..a as usize + 4].copy_from_slice(&v.to_le_bytes());
    }
    #[inline] pub fn st64(&mut self, a: u64, v: u64) {
        self.bytes[a as usize..a as usize + 8].copy_from_slice(&v.to_le_bytes());
    }
    #[inline]
    pub fn memcpy(&mut self, dst: u64, src: u64, n: u64) {
        let n = n as usize;
        if n == 0 { return; }
        let s = src as usize;
        let d = dst as usize;
        self.bytes.copy_within(s..s + n, d);
    }
    #[inline]
    pub fn exception_object(&mut self, obj: u64, v0: u32, v1: u32, v2: u32, v3: u32) {
        self.st32(obj, v0);
        self.st32(obj + 4, v1);
        self.st32(obj + 8, v2);
        self.st32(obj + 12, v3);
    }
    #[inline]
    pub fn throw_from_exception(&mut self, obj: u64) {
        self.throw_payload = [
            self.ld32(obj), self.ld32(obj + 4),
            self.ld32(obj + 8), self.ld32(obj + 12),
        ];
        self.throw_valid = true;
    }
}

// Raw-pointer accessors for the generated code: they let a load appear inside
// the arguments of a store, which `&mut self` methods would not allow.
#[inline] pub unsafe fn m_ld8(m: *const Mem, a: u64) -> u8 { (*m).bytes[a as usize] }
#[inline] pub unsafe fn m_ld16(m: *const Mem, a: u64) -> u16 {
    u16::from_le_bytes((*m).bytes[a as usize..a as usize + 2].try_into().unwrap())
}
#[inline] pub unsafe fn m_ld32(m: *const Mem, a: u64) -> u32 {
    u32::from_le_bytes((*m).bytes[a as usize..a as usize + 4].try_into().unwrap())
}
#[inline] pub unsafe fn m_ld64(m: *const Mem, a: u64) -> u64 {
    u64::from_le_bytes((*m).bytes[a as usize..a as usize + 8].try_into().unwrap())
}
#[inline] pub unsafe fn m_st8(m: *mut Mem, a: u64, v: u8) { (*m).bytes[a as usize] = v; }
#[inline] pub unsafe fn m_st16(m: *mut Mem, a: u64, v: u16) {
    (*m).bytes[a as usize..a as usize + 2].copy_from_slice(&v.to_le_bytes());
}
#[inline] pub unsafe fn m_st32(m: *mut Mem, a: u64, v: u32) {
    (*m).bytes[a as usize..a as usize + 4].copy_from_slice(&v.to_le_bytes());
}
#[inline] pub unsafe fn m_st64(m: *mut Mem, a: u64, v: u64) {
    (*m).bytes[a as usize..a as usize + 8].copy_from_slice(&v.to_le_bytes());
}
#[inline] pub unsafe fn m_frame_push(m: *mut Mem, size: u64) -> u64 { (*m).frame_push(size) }
#[inline] pub unsafe fn m_frame_pop(m: *mut Mem, fp: u64) { (*m).frame_pop(fp) }
#[inline] pub unsafe fn m_last_ret(m: *const Mem) -> u64 { (*m).last_ret }
#[inline] pub unsafe fn m_set_last_ret(m: *mut Mem, v: u64) { (*m).last_ret = v; }
#[inline] pub unsafe fn m_memcpy(m: *mut Mem, dst: u64, src: u64, n: u64) {
    let n = n as usize;
    if n == 0 { return; }
    let s = src as usize; let d = dst as usize;
    (*m).bytes.copy_within(s..s + n, d);
}
#[inline] pub unsafe fn m_exception_object(m: *mut Mem, obj: u64, v0: u32, v1: u32, v2: u32, v3: u32) {
    m_st32(m, obj, v0); m_st32(m, obj + 4, v1);
    m_st32(m, obj + 8, v2); m_st32(m, obj + 12, v3);
}
#[inline] pub unsafe fn m_throw_from_exception(m: *mut Mem, obj: u64) {
    let v = [m_ld32(m, obj), m_ld32(m, obj + 4), m_ld32(m, obj + 8), m_ld32(m, obj + 12)];
    (*m).throw_payload = v; (*m).throw_valid = true;
}
#[inline] pub unsafe fn m_throw_payload(m: *const Mem) -> [u32; 4] { (*m).throw_payload }
