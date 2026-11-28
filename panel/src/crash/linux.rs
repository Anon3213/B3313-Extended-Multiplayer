//! Crashes Rust cannot catch on Linux, such as a bad memory access in a graphics driver or a
//! stack overflow: Linux sends the failing thread a signal. Its handler runs on the thread's
//! alternate stack, where little can be done safely, so it notes the signal and wakes a thread
//! started beforehand, which writes the report while the failing one waits. Then the handler
//! puts back what handled the signal before, Rust's own report of a stack overflow or the
//! system's default, and sends the signal again: the process ends as it would have, and the
//! system may keep a core dump. No stack trace is taken: the thread may have stopped inside the
//! allocator, which taking one needs.

use super::report::{What, describe_signal};
use std::mem::MaybeUninit;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicU8, AtomicUsize, Ordering};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// The signals of a fault, which a report is written for.
const SIGNALS: [(libc::c_int, &str); 4] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGFPE, "SIGFPE"),
];
/// How long the failing thread waits for the report; writing one takes a moment.
const PATIENCE: Duration = Duration::from_secs(20);

/// Where reporting a crash has got to, as the two threads hand it between them.
const IDLE: u8 = 0;
const CRASHED: u8 = 1;
const REPORTED: u8 = 2;

static STEP: AtomicU8 = AtomicU8::new(IDLE);
static WRITER: OnceLock<Thread> = OnceLock::new();
/// The signal, the address it was about, and the failing thread's ID.
static SIGNAL: AtomicI32 = AtomicI32::new(0);
static ADDRESS: AtomicUsize = AtomicUsize::new(0);
static THREAD_ID: AtomicI32 = AtomicI32::new(0);
/// What handled each signal before, put back once the report is written.
static PREVIOUS: OnceLock<Vec<(libc::c_int, libc::sigaction)>> = OnceLock::new();

pub fn install() {
    let started = thread::Builder::new()
        .name("crash reporter".to_owned())
        .spawn(report_when_crashed);
    let Ok(writer) = started else {
        return;
    };
    if WRITER.set(writer.thread().clone()).is_err() {
        return;
    }
    let handler: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) = on_signal;
    #[expect(
        clippy::as_conversions,
        reason = "sigaction takes its handler as a number, and a function's address is one"
    )]
    let handler = handler as libc::sighandler_t;
    let mut previous = Vec::new();
    for (signal, _) in SIGNALS {
        // SAFETY: all zeroes is a valid sigaction: no handler, no flags and an empty mask,
        // which the lines that follow fill in.
        let mut action: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
        action.sa_sigaction = handler;
        // On the alternate stack Rust gives each thread, which a stack overflow leaves alone.
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        let mut before = MaybeUninit::<libc::sigaction>::uninit();
        // SAFETY: both pointers are valid for the call, which reads `action` and writes
        // `before`; the handler is a function of the program's, valid for its whole life.
        if unsafe { libc::sigaction(signal, &raw const action, before.as_mut_ptr()) } == 0 {
            // SAFETY: sigaction succeeded, so it wrote the action it replaced.
            previous.push((signal, unsafe { before.assume_init() }));
        }
    }
    let _ = PREVIOUS.set(previous);
}

/// Runs on the failing thread, on its alternate stack, and does only what is safe in a signal's
/// handler: atomics, waking a parked thread, sleeping and the signal calls.
extern "C" fn on_signal(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    // Only the first crash is reported: one while reporting must not wait on itself.
    let first = STEP
        .compare_exchange(IDLE, CRASHED, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    if let Some(writer) = WRITER.get().filter(|_| first) {
        SIGNAL.store(signal, Ordering::SeqCst);
        // SAFETY: Linux passes a handler installed with SA_SIGINFO a valid siginfo_t, or none.
        let info = unsafe { info.as_ref() };
        // SAFETY: for the signals handled here, a fault's, si_addr is the address it was about.
        let address = info.map_or(0, |info| unsafe { info.si_addr() }.addr());
        ADDRESS.store(address, Ordering::SeqCst);
        // SAFETY: gettid takes nothing and cannot fail.
        THREAD_ID.store(unsafe { libc::gettid() }, Ordering::SeqCst);
        writer.unpark();
        let started = Instant::now();
        while STEP.load(Ordering::SeqCst) < REPORTED && started.elapsed() < PATIENCE {
            thread::sleep(Duration::from_millis(10));
        }
    }
    put_back(signal);
    // SAFETY: takes no pointers. The signal is held back while this handler runs, and comes
    // once it returns, to what handled it before.
    unsafe { libc::raise(signal) };
}

/// Has `signal` handled again as it was before `install`, or as the system does by default.
fn put_back(signal: libc::c_int) {
    let before = PREVIOUS
        .get()
        .and_then(|all| all.iter().find(|&&(each, _)| each == signal))
        .map(|(_, action)| action);
    // Nothing more can be done if either fails: the signal then comes to this handler again,
    // which reports nothing a second time and puts back what it can.
    match before {
        Some(action) => {
            // SAFETY: `action` is a sigaction the system gave, valid to give back.
            let _ = unsafe { libc::sigaction(signal, action, std::ptr::null_mut()) };
        }
        None => {
            // SAFETY: takes no pointers.
            let _ = unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

/// The crash reporter thread: waits for a crash, then writes its report.
fn report_when_crashed() {
    while STEP.load(Ordering::SeqCst) < CRASHED {
        thread::park();
    }
    let signal = SIGNAL.load(Ordering::SeqCst);
    let name = SIGNALS
        .iter()
        .find(|&&(each, _)| each == signal)
        .map_or("a signal", |&(_, name)| name);
    let id = THREAD_ID.load(Ordering::SeqCst);
    let thread = std::fs::read_to_string(format!("/proc/self/task/{id}/comm"))
        .map_or_else(|_| id.to_string(), |name| name.trim_end().to_owned());
    let exception = describe_signal(name, ADDRESS.load(Ordering::SeqCst));
    let path = super::report_path(super::try_lock(&super::WRITTEN).as_ref());
    super::save(&What::Native { thread, exception }, None, None, path);
    STEP.store(REPORTED, Ordering::SeqCst);
}

/// Sends this thread SIGSEGV, as a bad memory access would, for the crash test.
pub fn raise_access_violation() {
    // SAFETY: takes no pointers. Its handler reports it and ends the process.
    unsafe { libc::raise(libc::SIGSEGV) };
}
