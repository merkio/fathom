mod common;

use common::Harness;

#[gpui_kit::test]
fn the_window_opens(cx: &mut gpui_kit::TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.run(&server, "select * from customers", common::customers());
    println!("{:#?}", h.labels());
}
