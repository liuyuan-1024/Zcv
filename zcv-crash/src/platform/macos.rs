use mach2::{mach_types::thread_act_array_t, port::mach_port_t};
use std::ptr;
/// task_threads 返回的端口与数组只由此守卫持有，恢复后释放。
pub(super) struct SuspendedThreads {
    threads: thread_act_array_t,
    count: u32,
    current: mach_port_t,
}
impl SuspendedThreads {
    pub(super) unsafe fn new() -> Self {
        let task = unsafe { mach2::traps::current_task() };
        let mut threads = ptr::null_mut();
        let mut count = 0;
        if unsafe { mach2::task::task_threads(task, &mut threads, &mut count) }
            != mach2::kern_return::KERN_SUCCESS
        {
            threads = ptr::null_mut();
            count = 0;
        }
        let current = unsafe { mach2::mach_init::mach_thread_self() };
        for index in 0..count {
            let thread = unsafe { *threads.add(index as usize) };
            if thread != current
                && unsafe { mach2::thread_act::thread_suspend(thread) }
                    != mach2::kern_return::KERN_SUCCESS
            {
                unsafe {
                    mach2::mach_port::mach_port_deallocate(task, thread);
                    *threads.add(index as usize) = 0;
                }
            }
        }
        Self {
            threads,
            count,
            current,
        }
    }
}
impl Drop for SuspendedThreads {
    fn drop(&mut self) {
        let task = unsafe { mach2::traps::current_task() };
        for index in 0..self.count {
            let thread = unsafe { *self.threads.add(index as usize) };
            if thread == 0 {
                continue;
            }
            if thread != self.current {
                unsafe {
                    mach2::thread_act::thread_resume(thread);
                }
            }
            unsafe {
                mach2::mach_port::mach_port_deallocate(task, thread);
            }
        }
        unsafe {
            mach2::mach_port::mach_port_deallocate(task, self.current);
            if !self.threads.is_null() {
                mach2::vm::mach_vm_deallocate(
                    task,
                    self.threads as u64,
                    u64::from(self.count) * size_of::<mach_port_t>() as u64,
                );
            }
        }
    }
}
