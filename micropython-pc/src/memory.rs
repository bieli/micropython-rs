//! The interpreter's memory on a PC, and the native stack it runs on.
//!
//! The buffers are allocated once, for the whole program, and lent to one
//! interpreter at a time: the REPL's soft reboot (Ctrl-D, Thonny's
//! Stop/Restart) gives them to the next interpreter instead of allocating
//! another 64 MB. The interpreter's `set_`/`with_` methods reset them.
//!
//! The `host` level allows 1000 nested calls; each takes some native stack
//! (a few KB in a release build, far more in a debug one), so everything runs
//! on a thread with a 256 MB stack (address space: only what's used becomes
//! memory), and `set_stack_floor` turns the last megabyte into a
//! `RecursionError` instead of a crash.

use std::sync::atomic::{AtomicUsize, Ordering};

use micropython_rs::heap::HeapEntry;
use micropython_rs::interpreter::FuncDef;
use micropython_rs::StmtCache;

/// The default heap: objects created at runtime (strings, lists, ...).
pub const DEFAULT_HEAP_MB: usize = 64;
/// The object table: the most a heap can have (object references are 16-bit).
const OBJECTS: usize = u16::MAX as usize;
/// The source of imported `.py` modules.
const MODULE_MEMORY: usize = 1024 * 1024;
/// Parsed statements kept for loops and functions (see `with_stmt_cache`).
const STMT_CACHE: usize = 64;
/// Functions alive at once: the most the interpreter has (`Value::Func(u8)`).
const FUNCS: usize = 255;

/// The interpreter thread's stack.
const STACK_BYTES: usize = 256 << 20;
/// Below the stack floor: room for the code that raises `RecursionError`.
const STACK_MARGIN: usize = 1 << 20;
/// An address near the top of the interpreter thread's stack.
static STACK_TOP: AtomicUsize = AtomicUsize::new(0);

/// Runs `f` on a thread with a stack the `host` level's 1000 nested calls
/// fit on; its result, or exit status 101 if it panicked.
pub fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .name("python".into())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let top = 0u8;
            STACK_TOP.store(std::ptr::addr_of!(top) as usize, Ordering::Relaxed);
            f()
        })
        .expect("a thread for the interpreter")
        .join()
        .unwrap_or_else(|_| std::process::exit(101))
}

/// The lowest stack address scripts may reach (`set_stack_floor`), on the
/// thread `on_big_stack` started.
pub fn stack_floor() -> Option<usize> {
    let top = STACK_TOP.load(Ordering::Relaxed);
    (top != 0).then(|| top.saturating_sub(STACK_BYTES - STACK_MARGIN))
}

pub struct Memory {
    heap: *mut [u8],
    table: *mut [HeapEntry],
    modules: *mut [u8],
    cache: *mut [StmtCache<'static>],
    funcs: *mut [Option<FuncDef<'static>>],
}

/// One interpreter's share: all of it.
pub struct Parts {
    pub heap: &'static mut [u8],
    pub table: &'static mut [HeapEntry],
    pub modules: &'static mut [u8],
    pub cache: &'static mut [StmtCache<'static>],
    pub funcs: &'static mut [Option<FuncDef<'static>>],
}

impl Memory {
    /// A heap of `heap_mb` megabytes (untouched pages cost nothing yet).
    pub fn new(heap_mb: usize) -> Self {
        fn leak<T: Clone>(value: T, n: usize) -> *mut [T] {
            Box::into_raw(vec![value; n].into_boxed_slice())
        }
        Memory {
            heap: leak(0u8, heap_mb << 20),
            table: leak(HeapEntry::FREE, OBJECTS),
            modules: leak(0u8, MODULE_MEMORY),
            cache: leak(StmtCache::EMPTY, STMT_CACHE),
            funcs: leak(None, FUNCS),
        }
    }

    /// The buffers, for a new interpreter.
    ///
    /// # Safety
    ///
    /// The interpreter that had them before must be gone (dropped).
    pub unsafe fn parts(&mut self) -> Parts {
        // SAFETY: the buffers were leaked in `new` and live for the whole
        // program; the caller guarantees no other reference to them is used
        unsafe {
            Parts {
                heap: &mut *self.heap,
                table: &mut *self.table,
                modules: &mut *self.modules,
                cache: &mut *self.cache,
                funcs: &mut *self.funcs,
            }
        }
    }
}
