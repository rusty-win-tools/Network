#[path = r"..\..\..\src\diagnosis.rs"]
pub mod diagnosis;
#[path = r"..\..\..\src\monitor.rs"]
pub mod monitor;

// The classic check worker signals a repaint when a phase changes. The pipe
// host consumes the signal before reading cached evidence instead.
#[derive(Clone, Default)]
pub struct UpdateSignal(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl UpdateSignal {
    fn request_repaint(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn changed(&self) -> bool {
        self.0.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

pub mod checks {
    mod pulse_ui {
        pub mod egui {
            pub use crate::UpdateSignal as Context;
        }
    }
    include!(r"..\..\..\src\checks.rs");
}
