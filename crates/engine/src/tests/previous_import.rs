//! LightCraft Classic's Previous Import (Recently Added in last-import mode): the photos of the last import alone,
//! whatever view was worked out before the mode was turned on, and still the same photos after one of them is
//! clicked, rated or edited.

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::{LibrarySource, Session};

/// Old photos from earlier in the month, then the last import: a run of photos written without a pause, one of
/// them with its time written another way (a space for the `T`, a fraction and a zone) as other importers and
/// older catalogs do.
fn library() -> (Session, Vec<PhotoId>) {
    let mut s = Session::new();
    let imported = [
        "2026-09-20T10:00:00",
        "2026-09-20T10:00:05",
        "2026-09-25T18:30:00",
        "2026-09-29T22:52:10",
        "2026-09-29 22:53:00",
        "2026-09-29T22:54:30.250-05:00",
    ];
    for (index, at) in imported.iter().enumerate() {
        let id = PhotoId(index as u64 + 1);
        let photo = Photo::new(id, Source::Demo { scene: 0 }, &format!("photo-{index}.jpg"), "JPEG", 2, 2, at);
        s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    }
    s.execute("library.source", &json!({"kind": "recentlyAdded"})).unwrap();
    assert_eq!(s.source, LibrarySource::RecentlyAdded);
    (s, vec![PhotoId(4), PhotoId(5), PhotoId(6)])
}

fn sorted(mut ids: Vec<PhotoId>) -> Vec<PhotoId> {
    ids.sort();
    ids
}

#[test]
fn previous_import_is_the_last_import_and_stays_it_after_a_click_and_an_edit() {
    // Given Recently Added worked out the way it was before the Classic window's first frame (the 30 days)
    let (mut s, last) = library();
    assert_eq!(s.visible_cloned().len(), 6, "the 30 days up to the last import");
    // When the Classic window turns Previous Import on
    s.last_import_only = true;
    // Then the view is the last import at once, the photo written another way included, not the list from before
    assert_eq!(sorted(s.visible_cloned().to_vec()), last, "Previous Import before any edit");
    assert_eq!(s.source_total(), Some(3));
    // When a photo of it is clicked, rated and edited
    s.execute("library.select", &json!({"ids": [5]})).unwrap();
    assert_eq!(sorted(s.visible_cloned().to_vec()), last, "after the click");
    s.execute("photo.rate", &json!({"rating": 3})).unwrap();
    assert_eq!(sorted(s.visible_cloned().to_vec()), last, "after the rating");
    s.execute("develop.set", &json!({"values": {"light.exposure": 0.3}})).unwrap();
    // Then it still shows the same photos, the one being edited among them
    assert_eq!(sorted(s.visible_cloned().to_vec()), last, "after the edit");
    assert_eq!(s.selection.active, Some(PhotoId(5)));
    // And turned off, Recently Added is the 30 days again
    s.last_import_only = false;
    assert_eq!(s.visible_cloned().len(), 6);
}
