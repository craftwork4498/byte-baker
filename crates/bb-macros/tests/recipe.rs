use bb_core::{Ctx, Value};

#[test]
fn recipe_macro_embeds_a_validated_recipe() {
    let recipe: bb_core::Recipe = bb_macros::recipe!("../../examples/decode.bbk");
    assert!(!recipe.steps.is_empty());
    let out = futures_lite_block_on(bb_core::run(&recipe, Value::from("/w=="), &Ctx::new(false)));
    assert_eq!(out.unwrap(), Some(Value::from("ff")));
    let raw: bb_core::Recipe = bb_macros::recipe!(r"../../examples/grep-errors.bbk");
    assert_eq!(raw.steps.len(), 2);
}

/// Every op in these recipes is synchronous, so the future is ready at once.
fn futures_lite_block_on<F: std::future::Future>(f: F) -> F::Output {
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => v,
        std::task::Poll::Pending => panic!("recipe unexpectedly waited"),
    }
}
