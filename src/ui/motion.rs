use super::{Color32, Ui, egui};

const TRANSITION_SECONDS: f32 = 0.16;

pub(super) fn system_duration() -> f32 {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::BOOL,
            UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW},
        };
        let mut enabled = BOOL(1);
        // This read-only query writes one BOOL into the caller's buffer.
        let queried = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::addr_of_mut!(enabled).cast()),
                Default::default(),
            )
        };
        if queried.is_ok() && !enabled.as_bool() {
            return 0.0;
        }
    }
    TRANSITION_SECONDS
}

pub(super) fn motion_fraction(ui: &Ui, id: egui::Id, active: bool) -> f32 {
    let duration = ui.style().animation_time;
    if duration == 0.0 {
        return if active { 1.0 } else { 0.0 };
    }
    ui.ctx()
        .animate_bool_with_time_and_easing(id, active, duration, egui::emath::easing::cubic_out)
}

pub(super) fn interaction_fill(
    ui: &Ui,
    response: &egui::Response,
    normal: Color32,
    hover: Color32,
    pressed: Color32,
) -> Color32 {
    let over = motion_fraction(
        ui,
        response.id.with("hover"),
        response.enabled() && response.hovered(),
    );
    if response.is_pointer_button_down_on() && response.enabled() {
        pressed
    } else {
        normal.lerp_to_gamma(hover, over)
    }
}
