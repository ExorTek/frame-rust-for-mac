//! Quality-of-service class for helper threads.
//!
//! On Apple Silicon the scheduler uses a thread's class to choose between performance and
//! efficiency cores. Background work that no one waits for runs as utility (REPORT PERF-14).

/// `QOS_CLASS_UTILITY` from `<sys/qos.h>`.
const QOS_CLASS_UTILITY: u32 = 0x11;

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
}

/// Puts the calling thread in the utility class. Threads it starts afterwards inherit it.
pub(crate) fn set_current_thread_utility() {
    // SAFETY: the call only changes the calling thread's scheduling class; a class constant with
    // a relative priority of 0 is valid.
    let code = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    if code != 0 {
        tracing::debug!(code, "utility QoS class not set");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn qos_class_self() -> u32;
    }

    #[test]
    fn the_class_of_the_calling_thread_changes() {
        std::thread::spawn(|| {
            set_current_thread_utility();
            // SAFETY: reads the calling thread's class; no arguments.
            assert_eq!(unsafe { qos_class_self() }, QOS_CLASS_UTILITY);
        })
        .join()
        .expect("thread");
    }
}
