use sglp_core::{encode_frame, Dimensions, Error, MessageType, RgbField, FORWARD};

fn main() -> Result<(), Error> {
    let dimensions = Dimensions::new(16, 8)?;
    let rgb = RgbField::uniform(dimensions, [255, 0, 0]);
    let frame = encode_frame(MessageType::LightField, 1, &rgb)?;
    let field = RgbField::new(dimensions, &rgb)?;
    println!(
        "{} wire bytes, forward sample {:?}",
        frame.len(),
        field.sample(FORWARD)?
    );
    Ok(())
}
