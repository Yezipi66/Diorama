//! Ctrl-C while a reply is in flight: noticing it instead of dying of it.
//!
//! # What this is for
//!
//! [`crate::chat`]'s module header lists the ways a conversation ends, and one
//! of them was "Ctrl-C, and there is no handler" — the kernel killing the
//! process in the middle of a sentence. The prompt now asks before leaving, but
//! that only covers the moment `readline` holds the terminal. For the ten to a
//! hundred seconds spent inside a blocking
//! [`ChatModel::reply`](dio_llm::chat::ChatModel::reply), Ctrl-C was still
//! fatal, and that is the *only* stretch of a conversation long enough for
//! anyone to want to interrupt.
//!
//! # ⚠ What it does not do
//!
//! **It does not make the wait shorter.** The request is inside a blocking
//! `block_on`, with retries behind it; nothing here reaches into that. What
//! changes is only what happens *when the wait ends*: the reply is thrown away
//! and the prompt comes back, instead of the process having died forty seconds
//! earlier. Saying "Ctrl-C cancels the reply" would be a lie the user discovers
//! at the worst possible moment — it cancels the *outcome*, not the call.
//!
//! Actually shortening it means an interruptible request: a change to the model
//! port, reaching through to the HTTP client, and one that has to abort the
//! retry loop rather than the attempt inside it. That is a separate piece of
//! work and this is deliberately not half of it.
//!
//! # ⭐ The objection this had to answer
//!
//! `chat.rs` says there is no signal handler in this workspace *on purpose*,
//! and gives the reason: a handler that does slow work makes Ctrl-C look like a
//! hang, which teaches the user to press it again — and the second press is the
//! one that kills the process mid-write. Ignoring that argument would have been
//! wrong; it is a good argument.
//!
//! It is answered rather than overruled. Two actions are registered for
//! `SIGINT`, and the order they run in is the whole design:
//!
//! 1. **restore the default and re-raise, but only if the flag is already
//!    set** — so a *second* Ctrl-C, from the user who has concluded that
//!    nothing is happening, kills the process exactly as it always did; and
//! 2. **set the flag** — which is what a first press does instead of dying.
//!
//! The escape hatch that was being defended is still there, one keystroke
//! further along. What is gone is only the case where the user pressed the key
//! *once*, meaning "not this one", and lost the conversation for it.
//!
//! # ⭐ Why `signal-hook` and not two lines of `libc`
//!
//! This crate is `#![forbid(unsafe_code)]`, and that is not a style rule to be
//! suspended for the one file that finds it inconvenient — `forbid` cannot even
//! be locally overridden, which is the point of choosing it over `deny`. The
//! first draft of this module wrote `libc::signal` in an `unsafe` block and did
//! not compile, correctly.
//!
//! Weakening the lint to `deny` so that this file could opt out would have been
//! changing the guard to admit the code it exists to keep out. `signal-hook`
//! is the alternative that does not require it: the unsafe part lives in a
//! crate whose entire job is to get it right, including the async-signal-safety
//! rules that make a handler so easy to write wrongly (allocating or locking in
//! one is undefined behaviour, not merely unwise). What is left here is a flag
//! and two registrations.

/// Start noticing Ctrl-C, and forget any that arrived before now.
///
/// Called before each read rather than once at startup, because the flag is
/// consumed by [`taken`]: leaving a stale one set would discard the *next*
/// reply, for a keystroke the user has already been answered about.
///
/// Registration itself happens once and is remembered. It is also allowed to
/// fail — see [`armed`].
pub fn arm() {
    imp::arm();
}

/// Whether a Ctrl-C arrived since [`arm`], clearing it.
///
/// Clearing is what makes this safe to ask more than once in a turn: the second
/// caller must not see a keystroke the first already acted on, or one press
/// would discard both a reply and the extraction behind it.
#[must_use]
pub fn taken() -> bool {
    imp::taken()
}

/// Whether the handler is actually installed.
///
/// ⚠ Exists because registration can fail, and a caller that assumed it could
/// not would be promising the user something this module is not delivering.
/// When this is `false`, [`taken`] is always `false` and Ctrl-C during a reply
/// does what it did before this module existed: it kills the process. That is a
/// worse outcome, not a broken one, so it is never a reason to refuse to start
/// a conversation — but it is a reason not to claim otherwise in the banner.
#[must_use]
pub fn armed() -> bool {
    imp::armed()
}

// ⚠ Everything below lives inside one of the two `imp` modules, including the
// flag itself. A helper hoisted out to be "shared" would be dead code in the
// default build, and `-D warnings` is a gate here — the shape of this file is
// set by the build that uses none of it.
#[cfg(all(feature = "rich-input", unix))]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};

    /// The flag, shared with the registered actions.
    ///
    /// One `AtomicBool` for the whole process, because there is one `SIGINT`
    /// for the whole process; a per-conversation flag would be a lie about
    /// what a signal is.
    fn flag() -> &'static Arc<AtomicBool> {
        static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
        FLAG.get_or_init(|| Arc::new(AtomicBool::new(false)))
    }

    /// Registers both actions, once, and reports whether it worked.
    fn installed() -> bool {
        static INSTALLED: OnceLock<bool> = OnceLock::new();
        *INSTALLED.get_or_init(|| {
            let shared = flag();
            // ⭐ Order is the design, not a detail. Actions run in the order
            // they were registered, so the conditional default is asked first
            // and sees the flag as it was *before* this press set it. First
            // press: flag is clear, so it does nothing and the second action
            // sets it. Second press: flag is still set, so the default comes
            // back and the signal is re-raised — the process dies, exactly as
            // it used to. Registering these the other way round would make the
            // very first Ctrl-C fatal again.
            signal_hook::flag::register_conditional_default(
                signal_hook::consts::SIGINT,
                Arc::clone(shared),
            )
            .is_ok()
                && signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(shared))
                    .is_ok()
        })
    }

    pub(super) fn arm() {
        installed();
        flag().store(false, Ordering::SeqCst);
    }

    pub(super) fn taken() -> bool {
        // Guarded, so that a failed registration cannot report a keystroke
        // nothing was listening for.
        installed() && flag().swap(false, Ordering::SeqCst)
    }

    pub(super) fn armed() -> bool {
        installed()
    }
}

/// The default build, and every non-unix one.
///
/// ⭐ Not a degraded mode — it is exactly the behaviour that existed before this
/// module, so the offline build keeps its promise of linking nothing that talks
/// to the machine. The `rich-input` build is the one where a human is sitting
/// at a terminal, which is the only place a keystroke can come from.
#[cfg(not(all(feature = "rich-input", unix)))]
mod imp {
    pub(super) fn arm() {}

    pub(super) fn taken() -> bool {
        false
    }

    pub(super) fn armed() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    /// ⚠ The flag is process-wide, and so is a signal. Two tests touching it
    /// from two threads is one test clearing the other's keystroke — which
    /// would fail rarely, on a machine with enough cores, which is the worst
    /// way for a test to be wrong. Serialised rather than made clever.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Ignores poisoning: a panic in one of these leaves a flag set, not an
    /// invariant broken, and the next test arms it again anyway.
    fn serially() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn nothing_is_interrupted_before_anything_is_pressed() {
        // Also the whole of the contract in the default build, where this is
        // the only answer the flag can ever give.
        let _guard = serially();
        super::arm();
        assert!(!super::taken());
    }

    #[cfg(all(feature = "rich-input", unix))]
    #[test]
    fn a_signal_is_noticed_once_and_then_forgotten() {
        // ⭐ Raises a real SIGINT at the process rather than setting the flag
        // directly. The half that would actually break is whether the handler
        // is installed and reachable at all — a flag flipped by a test proves
        // nothing about whether the kernel can get to it.
        //
        // ⚠ This test would kill the test runner if the ordering described in
        // `installed()` were wrong: the conditional default would restore
        // `SIG_DFL` and re-raise on this very first raise. It passing is
        // therefore also the evidence that the first Ctrl-C is survivable.
        let _guard = serially();
        assert!(super::armed(), "the SIGINT handler did not install");

        super::arm();
        signal_hook::low_level::raise(signal_hook::consts::SIGINT).expect("raise SIGINT");

        assert!(super::taken(), "the handler did not see SIGINT");
        assert!(
            !super::taken(),
            "the interrupt was reported twice; one press would discard two things"
        );
    }
}
