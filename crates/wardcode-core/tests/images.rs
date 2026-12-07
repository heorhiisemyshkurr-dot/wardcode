use wardcode_core::{IMAGE_LIMIT, image_data_url, image_paths};

#[test]
fn pictures_are_found_in_a_message() {
    assert_eq!(
        image_paths(r"like this [image: C:\a b\shot.png] and [image: /tmp/x.jpg]!"),
        vec![r"C:\a b\shot.png".to_string(), "/tmp/x.jpg".to_string()]
    );
    assert!(image_paths("no pictures [image: ] here [image").is_empty());
}

#[test]
fn a_picture_file_becomes_a_data_url() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("a.PNG");
    std::fs::write(&png, b"\x89PNG").unwrap();
    assert_eq!(image_data_url(png.to_str().unwrap()).unwrap(), "data:image/png;base64,iVBORw==");
    let jpg = dir.path().join("b.jpeg");
    std::fs::write(&jpg, b"hi").unwrap();
    assert!(image_data_url(jpg.to_str().unwrap()).unwrap().starts_with("data:image/jpeg;base64,"));
    let txt = dir.path().join("c.txt");
    std::fs::write(&txt, b"hi").unwrap();
    assert!(image_data_url(txt.to_str().unwrap()).unwrap_err().contains("PNG"));
    assert!(image_data_url(dir.path().join("gone.png").to_str().unwrap()).unwrap_err().contains("cannot read"));
    let big = dir.path().join("big.png");
    std::fs::File::create(&big).unwrap().set_len(IMAGE_LIMIT + 1).unwrap();
    assert!(image_data_url(big.to_str().unwrap()).unwrap_err().contains("larger"));
}
