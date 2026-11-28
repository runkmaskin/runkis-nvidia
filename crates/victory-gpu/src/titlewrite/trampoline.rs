//! The hot stores of `super::HOT_1_0_2_1` without a fault (`VICTORY_HOT_SITES=2`): at load
//! the instruction (with the instructions behind it, where it is shorter than a jump) is moved
//! into code of ours, and a jump to that takes its place. That code finds the store's address
//! and looks at the guards' bit for its block (`crate::watch`'s `PROTECTED`, read as it is laid
//! out: a pointer per 4 GiB to a bit per 64 KiB). Not guarded: the moved instructions, and back.
//! Guarded: the thread's registers are taken (`RtlCaptureContext`), and [`slow`] does the store
//! beside the guard as a fault would have it done (`super::store`: the 4 KiB parts it wrote are
//! told); what it cannot do it leaves to the moved instruction, whose fault goes the old way.
//!
//! A fault is some microseconds of the kernel's; this is a few instructions, or a call of ours
//! of well under one. The places, and how much is moved with each, were looked at in the
//! 1.0.2.1 image: no branch in their function lands inside what is moved (but its first
//! byte), and what is moved neither branches nor names the instruction pointer or the stack.
//! The bytes are compared before anything is changed; a place that differs is left alone.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;

/// A place: its offset in the image, the bytes moved (the store first), the store's length.
struct Site {
    offset: usize,
    bytes: &'static [u8],
    store: usize,
}

/// Of `super::HOT_1_0_2_1` and the stores behind them, those that can be moved so.
const SITES_1_0_2_1: &[Site] = &[
    // or byte [r9+9eh], 1
    Site { offset: 0x4e9d2ae, bytes: &[0x41, 0x80, 0x89, 0x9e, 0, 0, 0, 1], store: 8 },
    // mov [rbx], rdx ; mov [rcx+rax+48h], rbx (a free list's link and head)
    Site { offset: 0x18849c, bytes: &[0x48, 0x89, 0x13, 0x48, 0x89, 0x5c, 0x01, 0x48], store: 3 },
    Site { offset: 0x2474afc, bytes: &[0x48, 0x89, 0x13, 0x48, 0x89, 0x5c, 0x01, 0x48], store: 3 },
    // mov qword [r14], 0
    Site { offset: 0x4e9b4e2, bytes: &[0x49, 0xc7, 0x06, 0, 0, 0, 0], store: 7 },
    // and byte [rax+9ch], 0fbh
    Site { offset: 0x4ff4b68, bytes: &[0x80, 0xa0, 0x9c, 0, 0, 0, 0xfb], store: 7 },
    // lock inc dword [rbx+10h] ; mov rcx, [rbx+18h]
    Site { offset: 0x4e4e3d4, bytes: &[0xf0, 0xff, 0x43, 0x10, 0x48, 0x8b, 0x4b, 0x18], store: 4 },
    // vmovaps [r12], xmm3 ; [r12+10h], xmm0 ; [r12+20h], xmm1
    Site { offset: 0x4e336b1, bytes: &[0xc4, 0xc1, 0x78, 0x29, 0x1c, 0x24], store: 6 },
    Site { offset: 0x4e336b7, bytes: &[0xc4, 0xc1, 0x78, 0x29, 0x44, 0x24, 0x10], store: 7 },
    Site { offset: 0x4e336be, bytes: &[0xc4, 0xc1, 0x78, 0x29, 0x4c, 0x24, 0x20], store: 7 },
];

/// Diagnostics, since the start: calls of [`slow`] (the block was guarded), stores it did
/// beside the guard, stores it left to the instruction.
pub(crate) static CALLS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether `VICTORY_HOT_SITES` asks for this way.
pub fn asked() -> bool {
    std::env::var_os("VICTORY_HOT_SITES").is_some_and(|v| v == "2")
}

/// The `lea rax, [m]` of the store at the start of `code`; `None` if its address is the
/// instruction pointer's or the stack's, or it is not a store `super::decode` knows.
fn lea_rax(code: &[u8]) -> Option<Vec<u8>> {
    // SAFETY: plain data; the registers' values are not looked at for the layout.
    let context: CONTEXT = unsafe { std::mem::zeroed() };
    let mut padded = [0u8; 15];
    padded[..code.len().min(15)].copy_from_slice(&code[..code.len().min(15)]);
    let store = super::decode::store(&padded, &context)?;
    if store.near_ip_or_stack || store.len > code.len() {
        return None;
    }
    let modrm = padded[store.modrm_at];
    let mut out = vec![0x48 | store.xb, 0x8d, modrm & 0xc7];
    out.extend(&padded[store.modrm_at + 1..store.address_end]);
    Some(out)
}

/// The code for a site at `at` whose moved bytes are `moved` (the store `store` long),
/// placed at `stub`; `protected`: the address of the guards' pointers. With where in it the
/// moved instructions are.
fn stub_code(at: usize, moved: &[u8], store: usize, stub: usize, protected: usize) -> Option<(Vec<u8>, usize)> {
    let lea = lea_rax(&moved[..store])?;
    let mut c: Vec<u8> = Vec::with_capacity(512);
    // Fast: is the block guarded?
    c.extend([0x9c, 0x50, 0x51, 0x52]); // pushfq ; push rax, rcx, rdx
    c.extend(&lea);
    c.extend([0x48, 0x89, 0xc1, 0x48, 0xc1, 0xe9, 0x20]); // mov rcx, rax ; shr rcx, 32
    c.extend([0x48, 0x81, 0xf9, 0xff, 0x7f, 0, 0, 0x0f, 0x87, 0, 0, 0, 0]); // cmp rcx, 7fffh ; ja plain
    let ja = c.len() - 4;
    c.extend([0x48, 0xba]);
    c.extend((protected as u64).to_le_bytes()); // mov rdx, pointers
    c.extend([0x48, 0x8b, 0x0c, 0xca, 0x48, 0x85, 0xc9, 0x0f, 0x84, 0, 0, 0, 0]); // mov rcx, [rdx+rcx*8] ; test ; jz plain
    let jz = c.len() - 4;
    c.extend([0x48, 0x89, 0xc2, 0x48, 0xc1, 0xea, 0x16, 0x81, 0xe2, 0xff, 0x03, 0, 0]); // rdx = word
    c.extend([0x48, 0x8b, 0x0c, 0xd1]); // mov rcx, [rcx+rdx*8]
    c.extend([0x48, 0x89, 0xc2, 0x48, 0xc1, 0xea, 0x10, 0x83, 0xe2, 0x3f]); // rdx = bit
    c.extend([0x48, 0x0f, 0xa3, 0xd1, 0x0f, 0x83, 0, 0, 0, 0]); // bt rcx, rdx ; jnc plain
    let jnc = c.len() - 4;
    c.extend([0x5a, 0x59, 0x58, 0x9d]); // the title's registers and flags
    // Slow: the registers into a context on the stack, `slow`, and on from where it says.
    const FRAME: i32 = 0x800;
    const YMM: i32 = 0x40;
    const CTX: i32 = 0x240;
    c.extend([0x9c, 0x51]); // pushfq ; push rcx
    c.extend([0x48, 0x8d, 0x4c, 0x24, 0x10]); // lea rcx, [rsp+16]: the title's rsp
    for probe in [-0x400i32, -0x800, -0x840] {
        c.extend([0x85, 0x84, 0x24]); // test [rsp+probe], eax: the stack's pages in order
        c.extend(probe.to_le_bytes());
    }
    c.extend([0x48, 0x8d, 0xa4, 0x24]);
    c.extend((-FRAME).to_le_bytes()); // lea rsp, [rsp-800h]
    c.extend([0x48, 0x83, 0xe4, 0xc0]); // and rsp, -64
    c.extend([0x48, 0x89, 0x4c, 0x24, 0x20]); // mov [rsp+20h], rcx
    let ymm = |c: &mut Vec<u8>, op: u8| {
        for i in 0..16u8 {
            c.extend([0xc5, if i < 8 { 0xfe } else { 0x7e }, op, 0x84 | (i & 7) << 3, 0x24]);
            c.extend((YMM + 32 * i32::from(i)).to_le_bytes());
        }
    };
    ymm(&mut c, 0x7f); // vmovdqu [rsp+..], ymm0..15
    let ctx = |c: &mut Vec<u8>| {
        c.extend([0x48, 0x8d, 0x8c, 0x24]);
        c.extend(CTX.to_le_bytes()); // lea rcx, [rsp+CTX]
    };
    ctx(&mut c);
    c.extend([0xff, 0x15, 0, 0, 0, 0]); // call [rip+capture]
    let call_capture = c.len() - 4;
    ctx(&mut c);
    c.extend([0x48, 0x8b, 0x54, 0x24, 0x20]); // mov rdx, [rsp+20h]
    c.extend([0x4c, 0x8d, 0x05, 0, 0, 0, 0]); // lea r8, [rip+moved]
    let lea_moved = c.len() - 4;
    c.extend([0xff, 0x15, 0, 0, 0, 0]); // call [rip+slow]
    let call_slow = c.len() - 4;
    ymm(&mut c, 0x6f); // vmovdqu ymm0..15, [rsp+..]
    let field = |name: usize| CTX + name as i32;
    use std::mem::offset_of;
    let load = |c: &mut Vec<u8>, reg: u8, off: i32| {
        c.extend([0x48 | (reg >> 3) << 2, 0x8b, 0x84 | (reg & 7) << 3, 0x24]);
        c.extend(off.to_le_bytes());
    };
    load(&mut c, 0, field(offset_of!(CONTEXT, Rsp))); // rax = the title's rsp
    c.extend([0x8b, 0x8c, 0x24]);
    c.extend(field(offset_of!(CONTEXT, EFlags)).to_le_bytes()); // ecx = flags
    c.extend([0x48, 0x89, 0x48, 0xf0]); // [rax-16] = flags
    load(&mut c, 1, field(offset_of!(CONTEXT, Rip)));
    c.extend([0x48, 0x89, 0x48, 0xf8]); // [rax-8] = where on
    load(&mut c, 1, field(offset_of!(CONTEXT, Rax)));
    c.extend([0x48, 0x89, 0x48, 0xe8]); // [rax-24] = rax
    for (reg, off) in [
        (2, offset_of!(CONTEXT, Rdx)),
        (3, offset_of!(CONTEXT, Rbx)),
        (5, offset_of!(CONTEXT, Rbp)),
        (6, offset_of!(CONTEXT, Rsi)),
        (7, offset_of!(CONTEXT, Rdi)),
        (8, offset_of!(CONTEXT, R8)),
        (9, offset_of!(CONTEXT, R9)),
        (10, offset_of!(CONTEXT, R10)),
        (11, offset_of!(CONTEXT, R11)),
        (12, offset_of!(CONTEXT, R12)),
        (13, offset_of!(CONTEXT, R13)),
        (14, offset_of!(CONTEXT, R14)),
        (15, offset_of!(CONTEXT, R15)),
        (1, offset_of!(CONTEXT, Rcx)),
    ] {
        load(&mut c, reg, field(off));
    }
    c.extend([0x48, 0x8d, 0x60, 0xe8, 0x58, 0x9d, 0xc3]); // lea rsp, [rax-24] ; pop rax ; popfq ; ret
    // Plain: the moved instructions, and back.
    let plain = c.len();
    c.extend([0x5a, 0x59, 0x58, 0x9d]);
    let moved_at = c.len();
    c.extend(moved);
    c.push(0xe9);
    let back = (at + moved.len()) as i64 - (stub + c.len() + 4) as i64;
    c.extend(i32::try_from(back).ok()?.to_le_bytes());
    // The two functions' addresses.
    while c.len() % 8 != 0 {
        c.push(0xcc);
    }
    let capture_at = c.len();
    c.extend((capture_address()? as u64).to_le_bytes());
    let slow_at = c.len();
    c.extend((slow as *const () as u64).to_le_bytes());
    let rel32 = |c: &mut Vec<u8>, from: usize, to: usize| {
        let d = (to as i64 - (from as i64 + 4)) as i32;
        c[from..from + 4].copy_from_slice(&d.to_le_bytes());
    };
    rel32(&mut c, ja, plain);
    rel32(&mut c, jz, plain);
    rel32(&mut c, jnc, plain);
    rel32(&mut c, call_capture, capture_at);
    rel32(&mut c, lea_moved, moved_at);
    rel32(&mut c, call_slow, slow_at);
    Some((c, moved_at))
}

fn capture_address() -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: a module every process has, and a name.
    unsafe {
        let k = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        GetProcAddress(k, c"RtlCaptureContext".as_ptr().cast()).map(|f| f as usize)
    }
}

/// The thread's registers as they were before the store (`context`, taken in the stub, with
/// rcx and the flags on the title's stack at `title_rsp`), the store at `moved`: done beside the
/// guard, and the context made to go on behind it; or left to the instruction.
unsafe extern "system" fn slow(context: *mut CONTEXT, title_rsp: usize, moved: usize) {
    CALLS[0].fetch_add(1, Relaxed);
    // SAFETY: the context the stub took, on its own frame; the two words the stub pushed.
    let c = unsafe { &mut *context };
    unsafe {
        c.Rsp = title_rsp as u64;
        c.Rcx = ((title_rsp - 16) as *const u64).read();
        c.EFlags = ((title_rsp - 8) as *const u64).read() as u32;
    }
    c.Rip = moved as u64;
    let mut code = [0u8; 15];
    // SAFETY: our stub's code, 15 bytes and more.
    unsafe { std::ptr::copy_nonoverlapping(moved as *const u8, code.as_mut_ptr(), 15) };
    let done = super::decode::store(&code, c).is_some_and(|s| super::store(c, s.at));
    if done {
        CALLS[1].fetch_add(1, Relaxed);
    } else {
        CALLS[2].fetch_add(1, Relaxed);
        c.Rip = moved as u64;
    }
}

/// Code memory within a jump of `at`.
fn near(at: usize, len: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    let step = 64 << 10;
    let mut place = at.saturating_sub(1 << 30) / step * step;
    let end = at + (1 << 30);
    while place < end {
        // SAFETY: asks for fresh memory at a free address, or fails.
        let got = unsafe { VirtualAlloc(place as *const _, len, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        if got != 0 {
            return Some(got);
        }
        place += step;
    }
    None
}

/// Moves the sites of the 1.0.2.1 image mapped at `base` (`size` bytes) into stubs; the
/// addresses of their stores in the stubs (for `super::hot_sites_placed`). Nothing for another
/// image.
///
/// # Safety
/// The image stays mapped, and no thread runs its code yet.
pub unsafe fn apply(base: usize, size: usize, build: &str) -> Vec<usize> {
    // SAFETY: by the caller.
    unsafe { apply_sites(base, size, if build.starts_with(super::BUILD_1_0_2_1) { SITES_1_0_2_1 } else { &[] }) }
}

/// # Safety
/// As [`apply`].
unsafe fn apply_sites(base: usize, size: usize, sites: &[Site]) -> Vec<usize> {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut placed = Vec::new();
    if sites.is_empty() || !std::is_x86_feature_detected!("avx") {
        return placed;
    }
    const ROOM: usize = 1024;
    let Some(room) = near(base, ROOM * sites.len()) else {
        tracing::warn!("VICTORY_HOT_SITES=2: no code memory near the title; nothing changed");
        return placed;
    };
    let protected = crate::watch::protected_pointers();
    for (k, site) in sites.iter().enumerate() {
        let at = base + site.offset;
        if site.offset + site.bytes.len() > size {
            continue;
        }
        // SAFETY: inside the image.
        let there = unsafe { std::slice::from_raw_parts(at as *const u8, site.bytes.len()) };
        if there != site.bytes {
            tracing::warn!(offset = format_args!("{:#x}", site.offset), "VICTORY_HOT_SITES=2: not the bytes looked at; left alone");
            continue;
        }
        let stub = room + k * ROOM;
        let Some((code, moved_at)) = stub_code(at, site.bytes, site.store, stub, protected) else {
            continue;
        };
        let jump = (stub as i64 - (at as i64 + 5)) as i32;
        let mut old = 0;
        // SAFETY: our fresh code memory; then the site, made writable for the change and put
        // back, which nothing runs yet.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, code.len().min(ROOM));
            if code.len() > ROOM || VirtualProtect(at as *const _, site.bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                continue;
            }
            std::ptr::write_bytes(at as *mut u8, 0x90, site.bytes.len());
            (at as *mut u8).write(0xe9);
            std::ptr::copy_nonoverlapping(jump.to_le_bytes().as_ptr(), (at + 1) as *mut u8, 4);
            VirtualProtect(at as *const _, site.bytes.len(), old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), at as *const _, site.bytes.len());
        }
        placed.push(stub + moved_at);
    }
    tracing::info!(sites = placed.len(), "hot stores look at the guards themselves, no fault (VICTORY_HOT_SITES=2)");
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_taken_as_the_store_names_it() {
        // or byte [r9+9eh], 1 -> lea rax, [r9+9eh]
        assert_eq!(lea_rax(&[0x41, 0x80, 0x89, 0x9e, 0, 0, 0, 1]).unwrap(), [0x49, 0x8d, 0x81, 0x9e, 0, 0, 0]);
        // mov [rbx], rdx -> lea rax, [rbx]
        assert_eq!(lea_rax(&[0x48, 0x89, 0x13]).unwrap(), [0x48, 0x8d, 0x03]);
        // lock inc dword [rbx+10h] -> lea rax, [rbx+10h]
        assert_eq!(lea_rax(&[0xf0, 0xff, 0x43, 0x10]).unwrap(), [0x48, 0x8d, 0x43, 0x10]);
        // vmovaps [r12+10h], xmm0 -> lea rax, [r12+10h]
        assert_eq!(lea_rax(&[0xc4, 0xc1, 0x78, 0x29, 0x44, 0x24, 0x10]).unwrap(), [0x49, 0x8d, 0x44, 0x24, 0x10]);
        // mov [rcx+rax*8+5], edx
        assert_eq!(lea_rax(&[0x89, 0x54, 0xc1, 5]).unwrap(), [0x48, 0x8d, 0x44, 0xc1, 5]);
        // The stack's, the instruction pointer's: none.
        assert!(lea_rax(&[0x48, 0x89, 0x14, 0x24]).is_none());
        assert!(lea_rax(&[0x48, 0x89, 0x15, 0, 0, 0, 0]).is_none());
    }

    /// Memory a vector store may ask to lie on its boundary.
    #[repr(C, align(64))]
    struct Memory([u8; 0x400]);

    /// Code of a test's with sites like the title's, moved: what each leaves in memory, the
    /// registers and the flags is what it did, guarded memory or not; into guarded view memory
    /// it stores beside the guard, with no fault, and the asking tells the store's 4 KiB part.
    #[test]
    fn moved_stores_do_what_they_did_without_a_fault() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        let _one = crate::watch::tests::one();
        crate::watch::EXACT_IN_TEST.set(true);
        crate::titlewrite::HOT_IN_TEST.set(true);
        // Each: the moved bytes, the store's length, whether rcx is left the memory's address.
        let sites: &[(&[u8], usize, bool)] = &[
            (&[0x41, 0x80, 0x89, 0x9e, 0, 0, 0, 1], 8, true),
            (&[0x48, 0x89, 0x13, 0x48, 0x89, 0x5c, 0x01, 0x48], 3, true),
            (&[0xf0, 0xff, 0x43, 0x10, 0x48, 0x8b, 0x4b, 0x18], 4, false),
            (&[0xc4, 0xc1, 0x78, 0x29, 0x44, 0x24, 0x10], 7, true),
        ];
        type F = unsafe extern "system" fn(*mut u8, u64, *mut u64);
        const BLOCK: usize = crate::watch::PAGE;
        let (section, one, two) = crate::watch::tests::two_views(2 * BLOCK);
        crate::title_memory_section(section, 2 * BLOCK as u64, true);
        for &(site, store, pointer) in sites {
            // push rbx, r12 ; r10 = r8 ; rbx = r9 = r12 = rcx+100h ; xmm0 = rdx twice ; eax = 0 ;
            // rcx = rbx ; cmp rax, rax ; the site ; pushfq ; pop r11 ; [r10] = r11, rax, rcx,
            // rdx ; pop r12, rbx ; ret
            let mut code = vec![0x53, 0x41, 0x54, 0x4d, 0x89, 0xc2];
            code.extend([0x48, 0x8d, 0x99, 0, 1, 0, 0, 0x49, 0x89, 0xd9, 0x49, 0x89, 0xdc]);
            code.extend([0x66, 0x48, 0x0f, 0x6e, 0xc2, 0x66, 0x0f, 0x6c, 0xc0, 0x31, 0xc0]);
            code.extend([0x48, 0x89, 0xd9, 0x48, 0x39, 0xc0]);
            let at = code.len();
            code.extend(site);
            code.extend([0x9c, 0x41, 0x5b, 0x4d, 0x89, 0x1a, 0x49, 0x89, 0x42, 0x08, 0x49, 0x89, 0x4a, 0x10, 0x49, 0x89, 0x52, 0x18]);
            code.extend([0x41, 0x5c, 0x5b, 0xc3]);
            // What the plain code did to `mem` (at `base`), as at `there`: the free list's head
            // holds the address it was given.
            let same = |mem: &mut Memory, base: usize, there: usize| {
                if site[3] == 0x48 && site[4] == 0x89 {
                    mem.0[0x148..0x150].copy_from_slice(&((there + 0x100) as u64).to_le_bytes());
                }
                let _ = base;
            };
            // SAFETY: fresh code memory, twice, the second's site moved; memory of ours or the
            // two views, written by the code as the title's would be.
            unsafe {
                let place = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize;
                std::ptr::copy_nonoverlapping(code.as_ptr(), place as *mut u8, code.len());
                let second = place + 0x1000;
                std::ptr::copy_nonoverlapping(code.as_ptr(), second as *mut u8, code.len());
                let leaked: &'static [u8] = Box::leak(site.to_vec().into_boxed_slice());
                let placed = apply_sites(second, 0x1000, &[Site { offset: at, bytes: leaked, store }]);
                assert_eq!(placed.len(), 1, "{site:x?}");
                assert_eq!((second as *const u8).add(at).read(), 0xe9);
                let (plain, moved): (F, F) = (std::mem::transmute::<usize, F>(place), std::mem::transmute::<usize, F>(second));
                let out = |r: &mut [u64; 4], base: usize| {
                    if pointer {
                        r[2] = r[2].wrapping_sub(base as u64);
                    }
                    r[0] &= 0x8c5;
                };
                // Plain memory, never guarded.
                let mut a = Box::new(Memory([0; 0x400]));
                let mut b = Box::new(Memory([0; 0x400]));
                for value in [0x1234_5678_9abc_def0u64, 7] {
                    let (mut ra, mut rb) = ([0u64; 4], [0u64; 4]);
                    plain(a.0.as_mut_ptr(), value, ra.as_mut_ptr());
                    moved(b.0.as_mut_ptr(), value, rb.as_mut_ptr());
                    let (pa, pb) = (a.0.as_ptr() as usize, b.0.as_ptr() as usize);
                    same(&mut a, pa, pb);
                    assert!(a.0 == b.0, "{site:x?}");
                    out(&mut ra, pa);
                    out(&mut rb, pb);
                    assert_eq!(ra, rb, "{site:x?}: flags and registers");
                }
                // Guarded view memory: the stores land in the block's second 4 KiB part.
                let target = one + BLOCK + 4096 - 0x100;
                let mut done = 0;
                for round in 0..20u64 {
                    while crate::watch::title_memory_reading_now().is_none() {
                        std::thread::yield_now();
                    }
                    let _ = crate::watch::guard_parts(one, one + 2 * BLOCK);
                    let _ = crate::watch::guard_parts(two, two + 2 * BLOCK);
                    std::ptr::copy_nonoverlapping(target as *const u8, a.0.as_mut_ptr(), 0x400);
                    let before = CALLS[1].load(Relaxed);
                    let (mut ra, mut rb) = ([0u64; 4], [0u64; 4]);
                    plain(a.0.as_mut_ptr(), round * 3 + 1, ra.as_mut_ptr());
                    moved(target as *mut u8, round * 3 + 1, rb.as_mut_ptr());
                    let pa = a.0.as_ptr() as usize;
                    same(&mut a, pa, target);
                    let at_two = std::slice::from_raw_parts((two + BLOCK + 4096 - 0x100) as *const u8, 0x400);
                    assert!(at_two == &a.0[..], "{site:x?}, round {round}");
                    out(&mut ra, pa);
                    out(&mut rb, target);
                    assert_eq!(ra, rb, "{site:x?}: flags and registers, guarded");
                    if CALLS[1].load(Relaxed) > before {
                        done += 1;
                        let told = crate::watch::guard_parts(one, one + 2 * BLOCK).expect("a view");
                        // (Nothing, for a store that left the memory as it was.)
                        assert!(told.iter().all(|&t| t == (one / BLOCK + 1, 1 << 1)), "{site:x?}, round {round}: {told:x?}");
                    }
                }
                assert!(done > 5, "{site:x?}: {done} stores beside the guard, {CALLS:?}");
            }
        }
        crate::titlewrite::HOT_IN_TEST.set(false);
        crate::watch::EXACT_IN_TEST.set(false);
        crate::watch::tests::drop_views(section, &[one, two], 2 * BLOCK);
        crate::title_memory_section_gone(section);
    }
}