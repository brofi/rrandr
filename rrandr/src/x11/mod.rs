pub mod popup;
pub mod randr;

fn x_error_to_string(e: &x11rb::x11_utils::X11Error) -> String {
    let mut msg = format!("X11 {:?} error for value {}", e.error_kind, e.bad_value);
    if let Some(name) = e.request_name {
        msg.push_str(" in request ");
        msg.push_str(name);
    }
    msg
}
