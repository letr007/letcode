use super::*;
use image::Rgba;

#[test]
fn upload_sends_quiet_rgba_chunks_with_metadata_only_on_the_first() {
    let mut image = RgbaImage::new(1537, 1);
    image.put_pixel(1536, 0, Rgba([1, 2, 3, 4]));
    let mut out = Vec::new();
    upload(&mut out, 42, &image).unwrap();

    let full = "A".repeat(4096);
    let expected = format!(
        "\x1b_Ga=t,f=32,t=d,i=42,s=1537,v=1,q=2,m=1;{full}\x1b\\\
         \x1b_Gq=2,m=1;{full}\x1b\\\
         \x1b_Gq=2,m=0;AQIDBA==\x1b\\"
    );
    assert_eq!(out, expected.as_bytes());
}

#[test]
fn place_maps_source_pixels_to_cells_and_restores_the_cursor() {
    let mut out = Vec::new();
    place(&mut out, 42, 7, Rect::new(3, 5, 11, 9), (8, 12, 88, 144)).unwrap();
    assert_eq!(
        out,
        b"\x1b7\x1b[6;4H\x1b_Ga=p,i=42,p=7,x=8,y=12,w=88,h=144,c=11,r=9,C=1,q=2\x1b\\\x1b8"
    );
}

#[test]
fn remove_targets_one_placement_and_release_frees_the_image() {
    let mut out = Vec::new();
    remove(&mut out, 42, 7).unwrap();
    release(&mut out, 42).unwrap();
    assert_eq!(
        out,
        b"\x1b_Ga=d,d=i,i=42,p=7,q=2\x1b\\\x1b_Ga=d,d=I,i=42,q=2\x1b\\"
    );
}
