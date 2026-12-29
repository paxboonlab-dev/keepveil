//! Two-way merge with KeePass "Synchronize" semantics (architecture doc section 4).
//!
//! Both vaults are compared by uuid. The newer modification time wins; the loser is kept in the
//! entry's history. An object missing on one side is treated as deleted only if the other side
//! recorded its deletion *after* the surviving copy was last modified.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::Folder;
use crate::vault::{EntryMergeOutcome, Vault};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeReport {
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    /// Objects that differed on both sides and were resolved by timestamp.
    pub conflicts_resolved: usize,
}

impl MergeReport {
    pub fn is_empty(&self) -> bool {
        self.added == 0 && self.updated == 0 && self.deleted == 0
    }
}

fn deleted_after(del: &HashMap<Uuid, Option<DateTime<Utc>>>, id: Uuid, modified: DateTime<Utc>) -> bool {
    match del.get(&id) {
        Some(Some(t)) => *t > modified,
        Some(None) => true,
        None => false,
    }
}

/// Merge `other` into `local`.
pub fn merge(local: &mut Vault, other: &Vault) -> MergeReport {
    let mut report = MergeReport::default();
    let local_del = local.deleted_objects();
    let other_del = other.deleted_objects();

    // 1. Union of deletion records (newest time wins).
    for (id, t) in &other_del {
        local.record_deleted(*id, *t);
    }

    // 2. Folders from the other side, parents first.
    let other_folders: Vec<Folder> = other.folders();
    for f in &other_folders {
        let om = other.folder_modified(f.id).unwrap_or_default();
        match local.folder(f.id) {
            Some(lf) => {
                let lm = local.folder_modified(f.id).unwrap_or_default();
                let differs = lf.name != f.name || lf.parent != f.parent;
                if differs {
                    report.conflicts_resolved += 1;
                    if om > lm {
                        let mut nf = f.clone();
                        if nf.parent.is_some_and(|p| local.folder(p).is_none()) {
                            nf.parent = None;
                        }
                        if local.upsert_folder_at(&mut nf, Some(om)).is_ok() {
                            report.updated += 1;
                        }
                    }
                }
            }
            None => {
                if deleted_after(&local_del, f.id, om) {
                    continue;
                }
                let mut nf = f.clone();
                if nf.parent.is_some_and(|p| local.folder(p).is_none()) {
                    nf.parent = None;
                }
                if local.upsert_folder_at(&mut nf, Some(om)).is_ok() {
                    report.added += 1;
                }
            }
        }
    }

    // 3. Local folders the other side purged after our last change.
    let local_folders = local.folders();
    for f in &local_folders {
        if other.folder(f.id).is_some() {
            continue;
        }
        let lm = local.folder_modified(f.id).unwrap_or_default();
        if deleted_after(&other_del, f.id, lm) {
            // Items inside go to the recycle bin (same as a local delete), then drop the group.
            let _ = local.delete_folder(f.id);
            report.deleted += 1;
        }
    }

    // 4. Items from the other side.
    let mut icon_map = HashMap::new();
    for oi in other.items() {
        match local.item(oi.id) {
            Some(li) => {
                if oi.modified == li.modified {
                    if !local.entries_match_at_same_timestamp(other, oi.id, &li, &oi) {
                        report.conflicts_resolved += 1;
                    } else {
                        let _ = local.merge_entry_from(other, oi.id, &mut icon_map);
                    }
                    continue;
                }
                report.conflicts_resolved += 1;
                if matches!(
                    local.merge_entry_from(other, oi.id, &mut icon_map),
                    Ok(EntryMergeOutcome::UpdatedFromOther)
                ) {
                    report.updated += 1;
                }
            }
            None => {
                if deleted_after(&local_del, oi.id, oi.modified) {
                    continue;
                }
                if matches!(
                    local.merge_entry_from(other, oi.id, &mut icon_map),
                    Ok(EntryMergeOutcome::Added)
                ) {
                    report.added += 1;
                }
            }
        }
    }

    // 5. Local items the other side purged after our last change.
    for li in local.items() {
        if other.item(li.id).is_some() {
            continue;
        }
        if deleted_after(&other_del, li.id, li.modified) {
            local.remove_item_raw(li.id);
            report.deleted += 1;
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, Item};
    use crate::vault::{Credentials, KdfParams};
    use chrono::Duration;

    fn base() -> Vault {
        let mut v = Vault::create_with_kdf("Base", KdfParams::fast());
        let f = v.upsert_folder(Folder::new("Work")).unwrap();
        let mut a = Item::new(ItemKind::Login, "A");
        a.username = "a".into();
        a.folder = Some(f.id);
        v.upsert_item(a).unwrap();
        let b = Item::new(ItemKind::Note, "B");
        v.upsert_item(b).unwrap();
        v
    }

    /// Two devices start from the same saved file.
    fn two_copies() -> (Vault, Vault) {
        let mut v = base();
        let bytes = v.save(&Credentials::password("p")).unwrap();
        let c1 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        let c2 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        (c1, c2)
    }

    fn by_title(v: &Vault, t: &str) -> Item {
        v.items().into_iter().find(|i| i.title == t).unwrap()
    }

    #[test]
    fn newer_edit_wins_and_loser_goes_to_history() {
        let (mut c1, mut c2) = two_copies();
        let t0 = by_title(&c1, "A").modified;
        let mut a1 = by_title(&c1, "A");
        a1.password = "from-c1".into();
        c1.upsert_item_at(a1, Some(t0 + Duration::seconds(10))).unwrap();
        let mut a2 = by_title(&c2, "A");
        a2.password = "from-c2".into();
        c2.upsert_item_at(a2, Some(t0 + Duration::seconds(20))).unwrap();

        let r = c1.merge_from(&c2);
        assert_eq!(r.updated, 1);
        assert_eq!(r.conflicts_resolved, 1);
        assert_eq!(by_title(&c1, "A").password, "from-c2");
        // Merging the other way keeps c2's version (it is newer).
        let r2 = c2.merge_from(&c1);
        assert_eq!(r2.updated, 0);
        assert_eq!(by_title(&c2, "A").password, "from-c2");
        // Idempotent.
        assert!(c1.merge_from(&c2).is_empty());
    }

    #[test]
    fn new_items_on_both_sides_are_combined() {
        let (mut c1, mut c2) = two_copies();
        c1.upsert_item(Item::new(ItemKind::Login, "only-c1")).unwrap();
        c2.upsert_item(Item::new(ItemKind::Login, "only-c2")).unwrap();
        let r = c1.merge_from(&c2);
        assert_eq!(r.added, 1);
        assert_eq!(c1.items().len(), 4);
        let r = c2.merge_from(&c1);
        assert_eq!(r.added, 1);
        assert_eq!(c2.items().len(), 4);
    }

    #[test]
    fn purge_on_one_side_vs_edit_on_other() {
        // Purge is newer than the edit → the item disappears.
        let (mut c1, mut c2) = two_copies();
        let t0 = by_title(&c1, "B").modified;
        let mut b = by_title(&c1, "B");
        b.notes = "edited".into();
        c1.upsert_item_at(b.clone(), Some(t0)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        c2.purge_item(b.id).unwrap(); // deletion time = now, at least a second after the edit
        let r = c1.merge_from(&c2);
        assert_eq!(r.deleted, 1);
        assert!(c1.item(b.id).is_none());

        // Edit is newer than the purge → the item survives (and comes back on the purging side).
        let (mut c1, mut c2) = two_copies();
        let b = by_title(&c1, "B");
        c2.purge_item(b.id).unwrap();
        let mut b2 = b.clone();
        b2.notes = "edited later".into();
        c1.upsert_item_at(b2, Some(Utc::now() + Duration::seconds(30))).unwrap();
        let r = c1.merge_from(&c2);
        assert_eq!(r.deleted, 0);
        assert!(c1.item(b.id).is_some());
        let r = c2.merge_from(&c1);
        assert_eq!(r.added, 1);
        assert_eq!(by_title(&c2, "B").notes, "edited later");
    }

    #[test]
    fn trash_state_follows_the_winner() {
        let (mut c1, mut c2) = two_copies();
        let b = by_title(&c2, "B");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        c2.delete_item(b.id).unwrap();
        let r = c1.merge_from(&c2);
        assert_eq!(r.updated, 1);
        assert!(by_title(&c1, "B").deleted);
    }

    #[test]
    fn folder_rename_and_new_folder() {
        let (mut c1, mut c2) = two_copies();
        let mut f = c2.folders()[0].clone();
        f.name = "Renamed".into();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        c2.upsert_folder(f.clone()).unwrap();
        let sub = c2
            .upsert_folder(Folder { id: Uuid::nil(), name: "Sub".into(), parent: Some(f.id) })
            .unwrap();
        let r = c1.merge_from(&c2);
        assert_eq!(r.updated, 1);
        assert_eq!(r.added, 1);
        assert_eq!(c1.folder(f.id).unwrap().name, "Renamed");
        assert_eq!(c1.folder(sub.id).unwrap().parent, Some(f.id));
        assert!(c1.merge_from(&c2).is_empty());
    }

    #[test]
    fn merge_survives_save_and_reopen() {
        let (mut c1, mut c2) = two_copies();
        c2.upsert_item(Item::new(ItemKind::Card, "card")).unwrap();
        c1.merge_from(&c2);
        let bytes = c1.save(&Credentials::password("p")).unwrap();
        let re = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        assert_eq!(re.items().len(), 3);
    }

    #[test]
    fn merge_preserves_history_and_attachments_both_directions_and_across_reopen() {
        use keepass::db::{EntryId, Value};

        let (mut c1, mut c2) = two_copies();
        let a_id = by_title(&c1, "A").id;
        let b_id = by_title(&c2, "B").id;

        // Give both sides pre-existing AttachmentId(0) so unremapped IDs would collide.
        c1.database_mut()
            .entry_mut(EntryId::from(a_id))
            .unwrap()
            .add_attachment("c1-existing.bin", Value::unprotected(b"c1-zero".to_vec()));
        c2.database_mut()
            .entry_mut(EntryId::from(b_id))
            .unwrap()
            .add_attachment("c2-existing.bin", Value::unprotected(b"c2-zero".to_vec()));

        // On c1, create an entry with v1 history + historical attachment, then update with v2 protected attachment.
        let mut from_c1 = Item::new(ItemKind::Login, "Only C1");
        from_c1.password = "pw-v1".into();
        let c1_saved = c1.upsert_item(from_c1).unwrap();
        let c1_eid = EntryId::from(c1_saved.id);
        c1.database_mut()
            .entry_mut(c1_eid)
            .unwrap()
            .add_attachment("v1.txt", Value::unprotected(b"hist-v1-bytes".to_vec()));
        let mut c1_edit = c1.item(c1_saved.id).unwrap();
        c1_edit.password = "pw-v2".into();
        let c1_t2 = c1_edit.modified + Duration::seconds(10);
        c1.upsert_item_at(c1_edit, Some(c1_t2)).unwrap();
        {
            let mut em = c1.database_mut().entry_mut(c1_eid).unwrap();
            em.add_attachment("secret.key", Value::protected(b"prot-v2-bytes".to_vec()));
        }

        // On c2, create a trashed entry in Work with history + unprotected attachment.
        let work_id = c2.folders()[0].id;
        let mut from_c2 = Item::new(ItemKind::Note, "Only C2");
        from_c2.folder = Some(work_id);
        from_c2.notes = "note-v1".into();
        let c2_saved = c2.upsert_item(from_c2).unwrap();
        let c2_eid = EntryId::from(c2_saved.id);
        let mut c2_edit = c2.item(c2_saved.id).unwrap();
        c2_edit.notes = "note-v2".into();
        let c2_t2 = c2_edit.modified + Duration::seconds(15);
        c2.upsert_item_at(c2_edit, Some(c2_t2)).unwrap();
        c2.database_mut()
            .entry_mut(c2_eid)
            .unwrap()
            .add_attachment("readme.txt", Value::unprotected(b"c2-current-bytes".to_vec()));
        c2.delete_item(c2_saved.id).unwrap();

        let c1_expected_mod = c1.item(c1_saved.id).unwrap().modified;
        let c2_expected_mod = c2.item(c2_saved.id).unwrap().modified;

        // Merge both directions.
        let r1 = c1.merge_from(&c2);
        assert_eq!(r1.added, 1);
        let r2 = c2.merge_from(&c1);
        assert_eq!(r2.added, 1);

        let verify_both_entries = |v: &Vault, label: &str| {
            let e1 = v.database().entry(c1_eid).expect("c1 entry present");
            assert_eq!(e1.get_password(), Some("pw-v2"), "{label}: c1 current password");
            assert_eq!(v.item(c1_saved.id).unwrap().modified, c1_expected_mod, "{label}: c1 modified");
            let att1 = e1.attachment_by_name("secret.key").expect("c1 current attachment");
            assert_eq!(att1.data.get().as_slice(), b"prot-v2-bytes", "{label}: c1 att bytes");
            assert!(att1.data.is_protected(), "{label}: c1 att protected");
            let att1_v1 = e1.attachment_by_name("v1.txt").expect("c1 current v1 attachment");
            assert_eq!(att1_v1.data.get().as_slice(), b"hist-v1-bytes", "{label}: c1 current v1 bytes");
            let h1 = e1.history.as_ref().expect("c1 history");
            assert_eq!(h1.get_entries().len(), 1, "{label}: c1 history len");
            assert_eq!(h1.get_entries()[0].get_password(), Some("pw-v1"), "{label}: c1 history pw");
            let h1_ref = e1.historical(0).expect("c1 historical(0)");
            assert!(h1_ref.attachment_by_name("secret.key").is_none(), "{label}: v2 att not in history");
            let h1_att = h1_ref
                .attachment_by_name("v1.txt")
                .expect("c1 historical attachment");
            assert_eq!(h1_att.data.get().as_slice(), b"hist-v1-bytes", "{label}: c1 hist att bytes");

            let e2_item = v.item(c2_saved.id).expect("c2 item present");
            assert!(e2_item.deleted, "{label}: c2 remains trashed");
            assert_eq!(e2_item.folder, Some(work_id), "{label}: c2 previous folder preserved");
            assert_eq!(e2_item.modified, c2_expected_mod, "{label}: c2 modified");
            let e2 = v.database().entry(c2_eid).expect("c2 entry present");
            assert_eq!(e2.get("Notes"), Some("note-v2"), "{label}: c2 notes");
            let att2 = e2.attachment_by_name("readme.txt").expect("c2 current attachment");
            assert_eq!(att2.data.get().as_slice(), b"c2-current-bytes", "{label}: c2 att bytes");
            assert!(!att2.data.is_protected(), "{label}: c2 att unprotected");
            let h2 = e2.history.as_ref().expect("c2 history");
            assert_eq!(h2.get_entries().len(), 1, "{label}: c2 history len");
            assert_eq!(h2.get_entries()[0].get("Notes"), Some("note-v1"), "{label}: c2 hist notes");
        };

        verify_both_entries(&c1, "c1");
        verify_both_entries(&c2, "c2");

        // Pre-existing attachments must not be overwritten.
        assert_eq!(
            c1.database()
                .entry(EntryId::from(a_id))
                .unwrap()
                .attachment_by_name("c1-existing.bin")
                .unwrap()
                .data
                .get()
                .as_slice(),
            b"c1-zero"
        );
        assert_eq!(
            c2.database()
                .entry(EntryId::from(b_id))
                .unwrap()
                .attachment_by_name("c2-existing.bin")
                .unwrap()
                .data
                .get()
                .as_slice(),
            b"c2-zero"
        );

        // Save and reopen both vaults.
        let c1_bytes = c1.save(&Credentials::password("p")).unwrap();
        let c2_bytes = c2.save(&Credentials::password("p")).unwrap();
        let c1_re = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        let c2_re = Vault::open(&c2_bytes, &Credentials::password("p")).unwrap();
        verify_both_entries(&c1_re, "c1 reopened");
        verify_both_entries(&c2_re, "c2 reopened");

        // Re-merging after round-trip is idempotent.
        let mut c1_re_mut = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        assert!(c1_re_mut.merge_from(&c2_re).is_empty());
    }

    fn pseudo_random_bytes(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 16) as u8)
            .collect()
    }

    fn hist_passwords(v: &Vault, id: Uuid) -> Vec<String> {
        let e = v.database().entry(keepass::db::EntryId::from(id)).unwrap();
        e.history
            .as_ref()
            .map(|h| {
                h.get_entries()
                    .iter()
                    .map(|he| he.get_password().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn att_snapshot(e: &keepass::db::EntryRef<'_>) -> Vec<(String, bool, Vec<u8>)> {
        let mut out: Vec<(String, bool, Vec<u8>)> = e
            .attachments_named()
            .map(|(n, a)| (n.to_string(), a.data.is_protected(), a.data.get().clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn merge_1mib_attachment_and_10_history_versions_does_not_duplicate() {
        use keepass::db::{EntryId, Value};

        let payload = pseudo_random_bytes(1024 * 1024);
        let icon_png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

        let mut source = Vault::create_with_kdf("Src", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "Big");
        it.password = "v0".into();
        let t0 = it.modified;
        let saved = source.upsert_item_at(it, Some(t0)).unwrap();
        let eid = EntryId::from(saved.id);
        {
            let mut em = source.database_mut().entry_mut(eid).unwrap();
            em.add_attachment("big.bin", Value::protected(payload.clone()));
            let mut ic = em.set_icon_custom_new(icon_png.clone());
            ic.name = Some("shared".into());
        }
        for i in 1..=10 {
            let mut edit = source.item(saved.id).unwrap();
            edit.password = format!("v{i}");
            source
                .upsert_item_at(edit, Some(t0 + Duration::seconds(i * 10)))
                .unwrap();
        }
        let src_bytes = source.save(&Credentials::password("p")).unwrap();
        let source = Vault::open(&src_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(source.database().num_attachments(), 1);
        assert_eq!(source.database().num_custom_icons(), 1);

        let mut dest = Vault::create_with_kdf("Dest", KdfParams::fast());
        let r = dest.merge_from(&source);
        assert_eq!(r.added, 1);
        assert_eq!(dest.database().num_attachments(), 1, "attachment must not duplicate across history");
        assert_eq!(dest.database().num_custom_icons(), 1, "custom icon must not duplicate across history");

        let dest_bytes = dest.save(&Credentials::password("p")).unwrap();
        assert!(
            dest_bytes.len() <= (src_bytes.len() * 11) / 10,
            "dest size {} should be <= 1.1x source size {}",
            dest_bytes.len(),
            src_bytes.len()
        );

        let dest_re = Vault::open(&dest_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(dest_re.database().num_attachments(), 1);
        assert_eq!(dest_re.database().num_custom_icons(), 1);
        let e = dest_re.database().entry(eid).unwrap();
        assert_eq!(e.get_password(), Some("v10"));
        let cur_att = e.attachment_by_name("big.bin").unwrap();
        assert!(cur_att.data.is_protected());
        assert_eq!(cur_att.data.get(), &payload);
        assert_eq!(e.history.as_ref().unwrap().get_entries().len(), 10);
        for i in 0..10 {
            let h = e.historical(i).unwrap();
            assert_eq!(h.get_password(), Some(format!("v{}", 9 - i).as_str()));
            let hatt = h.attachment_by_name("big.bin").unwrap();
            assert!(hatt.data.is_protected());
            assert_eq!(hatt.data.get(), &payload);
            assert_eq!(h.custom_icon().unwrap().data, icon_png);
        }

        let mut dest_re_mut = Vault::open(&dest_bytes, &Credentials::password("p")).unwrap();
        assert!(dest_re_mut.merge_from(&source).is_empty());
    }

    #[test]
    fn merge_50_entries_sharing_one_custom_icon_keeps_single_icon() {
        use keepass::db::EntryId;

        let icon_png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 9, 8, 7, 6];
        let mut source = Vault::create_with_kdf("Icons", KdfParams::fast());
        let first = source.upsert_item(Item::new(ItemKind::Login, "Item 0")).unwrap();
        let icon_id = source
            .database_mut()
            .entry_mut(EntryId::from(first.id))
            .unwrap()
            .set_icon_custom_new(icon_png.clone())
            .id();
        for i in 1..50 {
            let saved = source
                .upsert_item(Item::new(ItemKind::Login, format!("Item {i}")))
                .unwrap();
            source
                .database_mut()
                .entry_mut(EntryId::from(saved.id))
                .unwrap()
                .set_icon_custom(icon_id)
                .unwrap();
        }
        let src_bytes = source.save(&Credentials::password("p")).unwrap();
        let source = Vault::open(&src_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(source.database().num_custom_icons(), 1);

        // Sub-case A: target does not have icon_id yet.
        let mut dest = Vault::create_with_kdf("Dest", KdfParams::fast());
        assert_eq!(dest.merge_from(&source).added, 50);
        assert_eq!(dest.database().num_custom_icons(), 1);
        let dest_bytes = dest.save(&Credentials::password("p")).unwrap();
        let dest_re = Vault::open(&dest_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(dest_re.database().num_custom_icons(), 1);
        for it in dest_re.items() {
            let e = dest_re.database().entry(EntryId::from(it.id)).unwrap();
            assert_eq!(e.custom_icon().unwrap().data, icon_png);
        }
        let mut dest_re_mut = Vault::open(&dest_bytes, &Credentials::password("p")).unwrap();
        assert!(dest_re_mut.merge_from(&source).is_empty());

        // Sub-case B: target already has the same icon_id.
        let mut shared_base = Vault::create_with_kdf("Shared", KdfParams::fast());
        let seed = shared_base.upsert_item(Item::new(ItemKind::Login, "Seed")).unwrap();
        let shared_icon_id = shared_base
            .database_mut()
            .entry_mut(EntryId::from(seed.id))
            .unwrap()
            .set_icon_custom_new(icon_png.clone())
            .id();
        let base_bytes = shared_base.save(&Credentials::password("p")).unwrap();
        let mut dest_b = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut src_b = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        for i in 0..10 {
            let saved = src_b
                .upsert_item(Item::new(ItemKind::Login, format!("Extra {i}")))
                .unwrap();
            src_b
                .database_mut()
                .entry_mut(EntryId::from(saved.id))
                .unwrap()
                .set_icon_custom(shared_icon_id)
                .unwrap();
        }
        assert_eq!(dest_b.merge_from(&src_b).added, 10);
        assert_eq!(dest_b.database().num_custom_icons(), 1);
        assert!(dest_b.database().custom_icon(shared_icon_id).is_some());
    }

    #[test]
    fn merge_distinct_attachments_across_versions_preserves_each_version() {
        use keepass::db::{Database, EntryId, GroupId, History, Value};

        let mut base = Vault::create_with_kdf("Distinct", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "MultiAtt");
        it.password = "v0".into();
        let t0 = it.modified;
        let saved = base.upsert_item_at(it, Some(t0)).unwrap();
        let eid = EntryId::from(saved.id);
        let root_gid: GroupId = base.database().root().id();
        {
            let mut em = base.database_mut().entry_mut(eid).unwrap();
            em.add_attachment("a.txt", Value::unprotected(b"v0-a".to_vec()));
        }
        let v0_bytes = base.save(&Credentials::password("p")).unwrap();

        // Build source with genuinely distinct attachment sets across v0..=v3 without hitting
        // keepass 0.17's remove_attachment_by_name history-wipe bug.
        let mut src = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        let blank_for = |id: EntryId, parent: GroupId| {
            let mut tmp = Database::new_with_root_id(parent);
            let mut root = tmp.root_mut();
            let mut e = root.add_entry_with_id(id).unwrap();
            e.history = None;
            (*e).clone()
        };
        let blank = blank_for(eid, root_gid);
        let stamp = |dt: DateTime<Utc>| {
            let mut t = keepass::db::Times::new();
            t.creation = Some(t0.naive_utc());
            t.last_modification = Some(dt.naive_utc());
            t.last_access = Some(dt.naive_utc());
            t.location_changed = Some(t0.naive_utc());
            t
        };

        let mut hist = History::default();
        let make_ver = |src: &mut Vault,
                        pw: &str,
                        dt: DateTime<Utc>,
                        base_entry: &keepass::db::Entry,
                        adds: &[(&str, bool, &[u8])]| {
            let mut em = src.database_mut().entry_mut(eid).unwrap();
            *em = base_entry.clone();
            em.set_unprotected("Title", "MultiAtt");
            em.set_protected("Password", pw);
            em.set_unprotected("_keepveil_kind", "login");
            em.times = stamp(dt);
            em.history = None;
            for &(name, prot, data) in adds {
                let val = if prot {
                    Value::protected(data.to_vec())
                } else {
                    Value::unprotected(data.to_vec())
                };
                em.add_attachment(name, val);
            }
            (*em).clone()
        };

        let v0_e = make_ver(&mut src, "v0", t0, &blank, &[("a.txt", false, b"v0-a")]);
        hist.add_entry(v0_e);
        let b_base = make_ver(&mut src, "b-base", t0, &blank, &[("b.txt", false, b"shared-b")]);
        let v1_e = make_ver(
            &mut src,
            "v1",
            t0 + Duration::seconds(10),
            &b_base,
            &[("a.txt", true, b"v1-a-new")],
        );
        hist.add_entry(v1_e);
        let v2_e = make_ver(&mut src, "v2", t0 + Duration::seconds(20), &b_base, &[]);
        hist.add_entry(v2_e);
        let _v3_e = make_ver(
            &mut src,
            "v3",
            t0 + Duration::seconds(30),
            &b_base,
            &[("c.txt", true, b"v3-c")],
        );
        src.database_mut().entry_mut(eid).unwrap().history = Some(hist);
        src.database_mut().remove_unused_attachments();
        let src_bytes = src.save(&Credentials::password("p")).unwrap();
        let src = Vault::open(&src_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(src.database().num_attachments(), 4);

        let verify = |v: &Vault, label: &str| {
            assert_eq!(v.database().num_attachments(), 4, "{label}: deduped attachment count");
            let e = v.database().entry(eid).unwrap();
            assert_eq!(e.get_password(), Some("v3"), "{label}: cur pw");
            assert_eq!(
                att_snapshot(&e),
                vec![
                    ("b.txt".into(), false, b"shared-b".to_vec()),
                    ("c.txt".into(), true, b"v3-c".to_vec()),
                ],
                "{label}: v3 atts"
            );
            let h0 = e.historical(0).unwrap();
            assert_eq!(h0.get_password(), Some("v2"), "{label}: h0 pw");
            assert_eq!(
                att_snapshot(&h0),
                vec![("b.txt".into(), false, b"shared-b".to_vec())],
                "{label}: v2 atts"
            );
            let h1 = e.historical(1).unwrap();
            assert_eq!(h1.get_password(), Some("v1"), "{label}: h1 pw");
            assert_eq!(
                att_snapshot(&h1),
                vec![
                    ("a.txt".into(), true, b"v1-a-new".to_vec()),
                    ("b.txt".into(), false, b"shared-b".to_vec()),
                ],
                "{label}: v1 atts"
            );
            let h2 = e.historical(2).unwrap();
            assert_eq!(h2.get_password(), Some("v0"), "{label}: h2 pw");
            assert_eq!(
                att_snapshot(&h2),
                vec![("a.txt".into(), false, b"v0-a".to_vec())],
                "{label}: v0 atts"
            );
        };

        // Merge into empty vault.
        let mut dest_empty = Vault::create_with_kdf("Empty", KdfParams::fast());
        assert_eq!(dest_empty.merge_from(&src).added, 1);
        verify(&dest_empty, "empty");
        let empty_bytes = dest_empty.save(&Credentials::password("p")).unwrap();
        let empty_re = Vault::open(&empty_bytes, &Credentials::password("p")).unwrap();
        verify(&empty_re, "empty reopened");
        let mut empty_re_mut = Vault::open(&empty_bytes, &Credentials::password("p")).unwrap();
        assert!(empty_re_mut.merge_from(&src).is_empty());

        // Merge into older v0 vault.
        let mut dest_v0 = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(dest_v0.merge_from(&src).updated, 1);
        verify(&dest_v0, "from v0");
        let v0_merged_bytes = dest_v0.save(&Credentials::password("p")).unwrap();
        let v0_re = Vault::open(&v0_merged_bytes, &Credentials::password("p")).unwrap();
        verify(&v0_re, "from v0 reopened");
        let mut v0_re_mut = Vault::open(&v0_merged_bytes, &Credentials::password("p")).unwrap();
        assert!(v0_re_mut.merge_from(&src).is_empty());
    }

    #[test]
    fn merge_older_self_with_newer_other_keeps_intermediate_history_and_attachments() {
        use keepass::db::{EntryId, Value};

        let mut base = Vault::create_with_kdf("Base", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "Seq");
        it.password = "v0".into();
        let t0 = it.modified;
        let saved = base.upsert_item_at(it, Some(t0)).unwrap();
        let eid = EntryId::from(saved.id);
        let v0_bytes = base.save(&Credentials::password("p")).unwrap();

        let mut self_old = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        let mut other_new = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        let icon_png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 4, 5, 6];
        for (i, pw) in ["v1", "v2", "v3"].iter().enumerate() {
            let mut edit = other_new.item(saved.id).unwrap();
            edit.password = (*pw).into();
            other_new
                .upsert_item_at(edit, Some(t0 + Duration::seconds((i as i64 + 1) * 10)))
                .unwrap();
        }
        {
            let mut em = other_new.database_mut().entry_mut(eid).unwrap();
            em.add_attachment("new.bin", Value::protected(b"new-payload".to_vec()));
            em.set_icon_custom_new(icon_png.clone());
        }

        let r = self_old.merge_from(&other_new);
        assert_eq!(r.updated, 1);

        let verify = |v: &Vault, label: &str| {
            let e = v.database().entry(eid).unwrap();
            assert_eq!(e.get_password(), Some("v3"), "{label}: cur");
            assert_eq!(hist_passwords(v, saved.id), vec!["v2", "v1", "v0"], "{label}: history");
            let att = e.attachment_by_name("new.bin").expect("new.bin present");
            assert!(att.data.is_protected());
            assert_eq!(att.data.get(), b"new-payload");
            assert_eq!(e.custom_icon().expect("custom icon present").data, icon_png);
        };
        verify(&self_old, "merged");
        let saved_bytes = self_old.save(&Credentials::password("p")).unwrap();
        let re = Vault::open(&saved_bytes, &Credentials::password("p")).unwrap();
        verify(&re, "reopened");
        let mut re_mut = Vault::open(&saved_bytes, &Credentials::password("p")).unwrap();
        assert!(re_mut.merge_from(&other_new).is_empty());
    }

    #[test]
    fn merge_diverged_existing_entry_both_directions_keeps_loser_and_intermediate_history() {
        use keepass::db::{EntryId, Value};

        let mut base = Vault::create_with_kdf("Base", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "Div");
        it.password = "v0".into();
        let t0 = it.modified;
        let saved = base.upsert_item_at(it, Some(t0)).unwrap();
        let eid = EntryId::from(saved.id);
        let v0_bytes = base.save(&Credentials::password("p")).unwrap();

        let mut a = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        let mut a1 = a.item(saved.id).unwrap();
        a1.password = "a1".into();
        a.upsert_item_at(a1, Some(t0 + Duration::seconds(10))).unwrap();
        let mut a2 = a.item(saved.id).unwrap();
        a2.password = "a2".into();
        a.upsert_item_at(a2, Some(t0 + Duration::seconds(20))).unwrap();
        a.database_mut()
            .entry_mut(eid)
            .unwrap()
            .add_attachment("a2.bin", Value::unprotected(b"from-a2".to_vec()));
        let a_orig_bytes = a.save(&Credentials::password("p")).unwrap();

        let mut b = Vault::open(&v0_bytes, &Credentials::password("p")).unwrap();
        let mut b1 = b.item(saved.id).unwrap();
        b1.password = "b1".into();
        b.upsert_item_at(b1, Some(t0 + Duration::seconds(15))).unwrap();
        let mut b2 = b.item(saved.id).unwrap();
        b2.password = "b2".into();
        b.upsert_item_at(b2, Some(t0 + Duration::seconds(30))).unwrap();
        b.database_mut()
            .entry_mut(eid)
            .unwrap()
            .add_attachment("b2.bin", Value::protected(b"from-b2".to_vec()));

        let verify = |v: &Vault, label: &str| {
            let e = v.database().entry(eid).unwrap();
            assert_eq!(e.get_password(), Some("b2"), "{label}: winner b2");
            assert_eq!(
                att_snapshot(&e),
                vec![("b2.bin".into(), true, b"from-b2".to_vec())],
                "{label}: b2 attachment"
            );
            assert_eq!(
                hist_passwords(v, saved.id),
                vec!["a2", "b1", "a1", "v0"],
                "{label}: merged history"
            );
            let h_a2 = e.historical(0).unwrap();
            assert_eq!(
                att_snapshot(&h_a2),
                vec![("a2.bin".into(), false, b"from-a2".to_vec())],
                "{label}: a2 history attachment"
            );
        };

        // Direction 1: other (b) is newer.
        let r1 = a.merge_from(&b);
        assert_eq!(r1.updated, 1);
        assert_eq!(r1.conflicts_resolved, 1);
        verify(&a, "other newer");
        let a_bytes = a.save(&Credentials::password("p")).unwrap();
        let a_re = Vault::open(&a_bytes, &Credentials::password("p")).unwrap();
        verify(&a_re, "other newer reopened");
        let mut a_re_mut = Vault::open(&a_bytes, &Credentials::password("p")).unwrap();
        assert!(a_re_mut.merge_from(&b).is_empty());

        // Direction 2: self (b) is newer -> MergeReport.updated must remain 0.
        let a_orig = Vault::open(&a_orig_bytes, &Credentials::password("p")).unwrap();
        let r2 = b.merge_from(&a_orig);
        assert_eq!(r2.updated, 0);
        assert!(r2.is_empty());
        assert_eq!(r2.conflicts_resolved, 1);
        verify(&b, "self newer");
        let b_bytes = b.save(&Credentials::password("p")).unwrap();
        let b_re = Vault::open(&b_bytes, &Credentials::password("p")).unwrap();
        verify(&b_re, "self newer reopened");
        let mut b_re_mut = Vault::open(&b_bytes, &Credentials::password("p")).unwrap();
        assert!(b_re_mut.merge_from(&a_orig).is_empty());
    }

    #[test]
    fn merge_same_second_versions_and_history_cap_at_10() {
        let mut base = Vault::create_with_kdf("Cap", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "SameSec");
        it.password = "v0".into();
        let t0 = it.modified;
        let saved = base.upsert_item_at(it, Some(t0)).unwrap();
        let base_bytes = base.save(&Credentials::password("p")).unwrap();

        // Sub-case A: two distinct versions share exact timestamp t0+10s.
        let mut c1 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut c2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut e1 = c1.item(saved.id).unwrap();
        e1.password = "same-sec-a".into();
        c1.upsert_item_at(e1, Some(t0 + Duration::seconds(10))).unwrap();
        let mut e1b = c1.item(saved.id).unwrap();
        e1b.password = "final".into();
        c1.upsert_item_at(e1b, Some(t0 + Duration::seconds(20))).unwrap();

        let mut e2 = c2.item(saved.id).unwrap();
        e2.password = "same-sec-b".into();
        c2.upsert_item_at(e2, Some(t0 + Duration::seconds(10))).unwrap();

        let r = c1.merge_from(&c2);
        assert_eq!(r.updated, 0);
        let h = hist_passwords(&c1, saved.id);
        assert_eq!(h.len(), 3, "both same-second versions plus v0 must be retained: {h:?}");
        assert!(h.contains(&"same-sec-a".to_string()));
        assert!(h.contains(&"same-sec-b".to_string()));
        assert_eq!(h[2], "v0");
        let c1_bytes = c1.save(&Credentials::password("p")).unwrap();
        let c1_re = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(hist_passwords(&c1_re, saved.id), h);
        let mut c1_re_mut = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        assert!(c1_re_mut.merge_from(&c2).is_empty());

        // Sub-case B: combined history > 10 keeps the newest 10 versions descending.
        let mut m1 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut m2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        for s in [1, 3, 5, 7, 9, 11, 13] {
            let mut x = m1.item(saved.id).unwrap();
            x.password = format!("t{s}");
            m1.upsert_item_at(x, Some(t0 + Duration::seconds(s))).unwrap();
        }
        for s in [2, 4, 6, 8, 10, 12] {
            let mut x = m2.item(saved.id).unwrap();
            x.password = format!("t{s}");
            m2.upsert_item_at(x, Some(t0 + Duration::seconds(s))).unwrap();
        }
        m1.merge_from(&m2);
        assert_eq!(m1.item(saved.id).unwrap().password, "t13");
        let expected: Vec<String> = (3..=12).rev().map(|s| format!("t{s}")).collect();
        assert_eq!(hist_passwords(&m1, saved.id), expected);
        let m1_bytes = m1.save(&Credentials::password("p")).unwrap();
        let m1_re = Vault::open(&m1_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(hist_passwords(&m1_re, saved.id), expected);

        // Sub-case C: diverged current versions at exact same timestamp preserve existing behavior.
        let mut s1 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut s2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut x1 = s1.item(saved.id).unwrap();
        x1.password = "keep-local".into();
        s1.upsert_item_at(x1, Some(t0 + Duration::seconds(5))).unwrap();
        let mut x2 = s2.item(saved.id).unwrap();
        x2.password = "drop-other".into();
        s2.upsert_item_at(x2, Some(t0 + Duration::seconds(5))).unwrap();
        let rs = s1.merge_from(&s2);
        assert_eq!(rs.conflicts_resolved, 1);
        assert_eq!(rs.updated, 0);
        assert_eq!(s1.item(saved.id).unwrap().password, "keep-local");
    }

    #[test]
    fn merge_winner_folder_change_and_recycle_bin_restore() {
        let (mut c1, mut c2) = two_copies();
        let a = by_title(&c1, "A");
        let t0 = a.modified;

        // Sub-case A: winner moved to a new folder.
        let personal = c2.upsert_folder(Folder::new("Personal")).unwrap();
        let mut a2 = a.clone();
        a2.folder = Some(personal.id);
        a2.password = "moved".into();
        c2.upsert_item_at(a2, Some(t0 + Duration::seconds(10))).unwrap();
        let r = c1.merge_from(&c2);
        assert_eq!(r.updated, 1);
        let moved = c1.item(a.id).unwrap();
        assert_eq!(moved.folder, Some(personal.id));
        assert!(!moved.deleted);
        let c1_bytes = c1.save(&Credentials::password("p")).unwrap();
        let c1_re = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(c1_re.item(a.id).unwrap().folder, Some(personal.id));
        let mut c1_re_mut = Vault::open(&c1_bytes, &Credentials::password("p")).unwrap();
        assert!(c1_re_mut.merge_from(&c2).is_empty());

        // Sub-case B: winner moved to Recycle Bin; restoring returns it to Work.
        let (mut d1, mut d2) = two_copies();
        let d_work_id = d1.folders()[0].id;
        let target = by_title(&d1, "A");
        assert_eq!(target.folder, Some(d_work_id));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        d2.delete_item(target.id).unwrap();
        let rd = d1.merge_from(&d2);
        assert_eq!(rd.updated, 1);
        let trashed = d1.item(target.id).unwrap();
        assert!(trashed.deleted);
        assert_eq!(trashed.folder, Some(d_work_id));
        let d1_bytes = d1.save(&Credentials::password("p")).unwrap();
        let mut d1_re = Vault::open(&d1_bytes, &Credentials::password("p")).unwrap();
        assert!(d1_re.item(target.id).unwrap().deleted);
        assert_eq!(d1_re.item(target.id).unwrap().folder, Some(d_work_id));
        d1_re.restore_item(target.id).unwrap();
        let restored = d1_re.item(target.id).unwrap();
        assert!(!restored.deleted);
        assert_eq!(restored.folder, Some(d_work_id));
    }

    #[test]
    fn idempotent_merge_with_deleted_objects_does_not_mark_dirty() {
        let (mut c1, _) = two_copies();
        let b = by_title(&c1, "B");
        c1.purge_item(b.id).unwrap();
        let bytes = c1.save(&Credentials::password("p")).unwrap();

        let mut d1 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        let d2 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        assert!(!d1.deleted_objects().is_empty());
        assert!(!d1.has_unsaved_changes());

        let r = d1.merge_from(&d2);
        assert!(r.is_empty());
        assert!(
            !d1.has_unsaved_changes(),
            "idempotent merge with identical tombstones must not mark vault dirty"
        );
    }

    #[test]
    fn merge_same_second_kdbx_extended_metadata_and_no_winner_dup_in_history() {
        use keepass::db::{Database, EntryId, GroupId, History};

        let mut base = Vault::create_with_kdf("ExtMeta", KdfParams::fast());
        let mut it = Item::new(ItemKind::Login, "Meta");
        it.password = "same-pw".into();
        let t0 = it.modified;
        let saved = base.upsert_item_at(it, Some(t0)).unwrap();
        let eid = EntryId::from(saved.id);
        let root_gid: GroupId = base.database().root().id();
        let base_bytes = base.save(&Credentials::password("p")).unwrap();

        let make_blank = || {
            let mut tmp = Database::new_with_root_id(root_gid);
            let mut root = tmp.root_mut();
            let mut e = root.add_entry_with_id(eid).unwrap();
            e.history = None;
            (*e).clone()
        };

        let mut c1 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut c2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let t_same = (t0 + Duration::seconds(10)).naive_utc();
        let t_final = (t0 + Duration::seconds(20)).naive_utc();

        // Build c1 history with override_url = "https://one.example" at t_same, current at t_final.
        let h1 = {
            let mut e = make_blank();
            e.set_unprotected("Title", "Meta");
            e.set_protected("Password", "same-pw");
            e.set_unprotected("_keepveil_kind", "login");
            e.override_url = Some("https://one.example".into());
            e.times.last_modification = Some(t_same);
            e
        };
        {
            let mut em = c1.database_mut().entry_mut(eid).unwrap();
            em.override_url = Some("https://final.example".into());
            em.times.last_modification = Some(t_final);
            let mut hist = History::default();
            hist.add_entry(h1);
            em.history = Some(hist);
        }

        // Build c2 with override_url = "https://two.example" at t_same AND an anomalous duplicate of c1's final entry in history.
        let dup_final = {
            let mut e = (*c1.database().entry(eid).unwrap()).clone();
            e.history = None;
            e
        };
        let h2 = {
            let mut e = make_blank();
            e.set_unprotected("Title", "Meta");
            e.set_protected("Password", "same-pw");
            e.set_unprotected("_keepveil_kind", "login");
            e.override_url = Some("https://two.example".into());
            e.times.last_modification = Some(t_same);
            e
        };
        {
            let mut em = c2.database_mut().entry_mut(eid).unwrap();
            *em = h2;
            let mut hist = History::default();
            hist.add_entry(dup_final);
            em.history = Some(hist);
        }

        c1.merge_from(&c2);
        let e = c1.database().entry(eid).unwrap();
        let urls: Vec<Option<&str>> = e
            .history
            .as_ref()
            .unwrap()
            .get_entries()
            .iter()
            .map(|he| he.override_url.as_deref())
            .collect();
        assert_eq!(urls.len(), 2, "both same-second extended-metadata revisions must survive and winner dup must be dropped: {urls:?}");
        assert!(urls.contains(&Some("https://one.example")));
        assert!(urls.contains(&Some("https://two.example")));
        assert!(!urls.contains(&Some("https://final.example")));
    }

    fn make_entry_snapshot(
        eid: keepass::db::EntryId,
        root_gid: keepass::db::GroupId,
        title: &str,
        password: &str,
        modified: chrono::NaiveDateTime,
    ) -> keepass::db::Entry {
        use keepass::db::Database;
        let mut tmp = Database::new_with_root_id(root_gid);
        let mut root = tmp.root_mut();
        let mut e = root.add_entry_with_id(eid).unwrap();
        e.history = None;
        e.set_unprotected("Title", title);
        e.set_protected("Password", password);
        e.set_unprotected("_keepveil_kind", "login");
        e.times.last_modification = Some(modified);
        (*e).clone()
    }

    fn build_vault_with_25_history(
        max_items: Option<isize>,
    ) -> (Vault, Uuid, chrono::DateTime<chrono::Utc>, Vec<String>) {
        use keepass::db::{EntryId, History};

        let mut v = Vault::create_with_kdf("Hist25", KdfParams::fast());
        v.database_mut().meta.history_max_items = max_items;
        let mut it = Item::new(ItemKind::Login, "H");
        it.password = "v25".into();
        let t0 = it.modified;
        let saved = v.upsert_item_at(it, Some(t0 + Duration::seconds(25))).unwrap();
        let eid = EntryId::from(saved.id);
        let root_gid = v.database().root().id();

        let mut hist = History::default();
        let mut expected = Vec::with_capacity(25);
        for i in 0..25 {
            let pw = format!("v{i}");
            expected.push(pw.clone());
            let he = make_entry_snapshot(
                eid,
                root_gid,
                "H",
                &pw,
                (t0 + Duration::seconds(i)).naive_utc(),
            );
            hist.add_entry(he);
        }
        expected.reverse();
        {
            let mut em = v.database_mut().entry_mut(eid).unwrap();
            em.history = Some(hist);
        }
        (v, saved.id, t0, expected)
    }

    #[test]
    fn merge_identical_25_history_versions_preserves_all_and_stays_clean() {
        for max_opt in [Some(10), None, Some(50), Some(-1)] {
            let (mut base, id, _t0, expected_25) = build_vault_with_25_history(max_opt);
            let bytes = base.save(&Credentials::password("p")).unwrap();
            let mut v1 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
            let v2 = Vault::open(&bytes, &Credentials::password("p")).unwrap();
            assert_eq!(hist_passwords(&v1, id), expected_25, "max_opt={max_opt:?}");
            assert!(!v1.has_unsaved_changes(), "max_opt={max_opt:?}");

            let r = v1.merge_from(&v2);
            assert!(r.is_empty(), "max_opt={max_opt:?}: {r:?}");
            assert!(
                !v1.has_unsaved_changes(),
                "identical merge must not mark vault dirty (max_opt={max_opt:?})"
            );
            assert_eq!(
                hist_passwords(&v1, id),
                expected_25,
                "identical merge must preserve all 25 history versions in order (max_opt={max_opt:?})"
            );
        }

        // Test 2: edit another entry with history_max_items = Some(10), save/reopen, merge to remote.
        let (mut base, id, t0, expected_25) = build_vault_with_25_history(Some(10));
        let mut other = Item::new(ItemKind::Login, "Other");
        other.password = "o0".into();
        let other_saved = base.upsert_item_at(other, Some(t0)).unwrap();
        let bytes = base.save(&Credentials::password("p")).unwrap();

        let mut local = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        let mut remote = Vault::open(&bytes, &Credentials::password("p")).unwrap();
        let mut edited = local.item(other_saved.id).unwrap();
        edited.password = "o1".into();
        local.upsert_item_at(edited, Some(t0 + Duration::seconds(60))).unwrap();
        let local_bytes = local.save(&Credentials::password("p")).unwrap();
        let local_re = Vault::open(&local_bytes, &Credentials::password("p")).unwrap();

        let r = remote.merge_from(&local_re);
        assert_eq!(r.updated, 1);
        assert_eq!(remote.item(other_saved.id).unwrap().password, "o1");
        assert_eq!(hist_passwords(&remote, id), expected_25);

        let remote_bytes = remote.save(&Credentials::password("p")).unwrap();
        let remote_re = Vault::open(&remote_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(remote_re.item(other_saved.id).unwrap().password, "o1");
        assert_eq!(hist_passwords(&remote_re, id), expected_25);
    }

    #[test]
    fn merge_history_limit_respects_max_of_10_self_and_other() {
        use keepass::db::{EntryId, History};

        // Test 3: both have 25 history entries; other adds one new edit (v26 -> 26 history entries).
        for max_opt in [Some(50), Some(-1), Some(10), None] {
            let (mut base, id, t0, expected_25) = build_vault_with_25_history(max_opt);
            let bytes = base.save(&Credentials::password("p")).unwrap();
            let mut a = Vault::open(&bytes, &Credentials::password("p")).unwrap();
            let mut b = Vault::open(&bytes, &Credentials::password("p")).unwrap();

            let eid = EntryId::from(id);
            let prev_v25 = {
                let mut e = (*b.database().entry(eid).unwrap()).clone();
                e.history = None;
                e
            };
            {
                let mut em = b.database_mut().entry_mut(eid).unwrap();
                let mut new_hist = History::default();
                new_hist.add_entry(prev_v25);
                if let Some(old_hist) = em.history.take() {
                    for he in old_hist.get_entries() {
                        new_hist.add_entry(he.clone());
                    }
                }
                em.set_protected("Password", "v26");
                em.times.last_modification = Some((t0 + Duration::seconds(26)).naive_utc());
                em.history = Some(new_hist);
            }

            let r = a.merge_from(&b);
            assert_eq!(r.updated, 1, "max_opt={max_opt:?}");
            assert_eq!(a.item(id).unwrap().password, "v26");
            let got = hist_passwords(&a, id);
            match max_opt {
                Some(50) | Some(-1) => {
                    let mut exp = Vec::with_capacity(26);
                    exp.push("v25".to_string());
                    exp.extend(expected_25.iter().cloned());
                    assert_eq!(got, exp, "max_opt={max_opt:?}");
                }
                Some(10) | None => {
                    let exp: Vec<String> = (16..=25).rev().map(|i| format!("v{i}")).collect();
                    assert_eq!(got, exp, "max_opt={max_opt:?}");
                }
                _ => unreachable!(),
            }
        }

        // Test 4: merge 25-history source into empty vault whose history_max_items is Some(10).
        for max_opt in [Some(50), Some(-1), Some(10), None] {
            let (mut src, id, _t0, expected_25) = build_vault_with_25_history(max_opt);
            let src_bytes = src.save(&Credentials::password("p")).unwrap();
            let src_re = Vault::open(&src_bytes, &Credentials::password("p")).unwrap();

            let mut dst = Vault::create_with_kdf("EmptyDst", KdfParams::fast());
            dst.database_mut().meta.history_max_items = Some(10);
            let r = dst.merge_from(&src_re);
            assert_eq!(r.added, 1, "max_opt={max_opt:?}");
            let got = hist_passwords(&dst, id);
            match max_opt {
                Some(50) | Some(-1) => {
                    assert_eq!(got, expected_25, "max_opt={max_opt:?}");
                }
                Some(10) | None => {
                    let exp: Vec<String> = (15..=24).rev().map(|i| format!("v{i}")).collect();
                    assert_eq!(got, exp, "max_opt={max_opt:?}");
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn merge_custom_icon_deduplicated_across_20_sync_rounds_and_distinct_icons_kept() {
        use keepass::db::EntryId;

        let icon_a = b"fake-png-icon-alpha-keepveil-0001".to_vec();
        let icon_b = b"fake-png-icon-beta-keepveil-0002".to_vec();

        // Test 5: B sets icon_a, edits & syncs 20 rounds while A pulls each round.
        let mut base = Vault::create_with_kdf("Icon20B", KdfParams::fast());
        let base_bytes = base.save(&Credentials::password("p")).unwrap();
        let mut remote = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut a = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut b = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();

        let mut it = Item::new(ItemKind::Login, "Iconed");
        it.password = "r0".into();
        let t0 = it.modified;
        let saved = b.upsert_item_at(it, Some(t0)).unwrap();
        {
            let mut em = b.database_mut().entry_mut(EntryId::from(saved.id)).unwrap();
            let mut ci = em.set_icon_custom_new(icon_a.clone());
            ci.name = Some("alpha.png".into());
        }
        remote.merge_from(&b);
        a.merge_from(&remote);

        for round in 1..=20 {
            let mut cur = b.item(saved.id).unwrap();
            cur.password = format!("r{round}");
            b.upsert_item_at(cur, Some(t0 + Duration::seconds(round * 10))).unwrap();
            remote.merge_from(&b);
            a.merge_from(&remote);
        }

        for (label, vault) in [("a", &mut a), ("b", &mut b), ("remote", &mut remote)] {
            assert_eq!(
                vault.database().iter_all_custom_icons().count(),
                1,
                "test5 {label} before reopen must have 1 custom icon"
            );
            let bytes = vault.save(&Credentials::password("p")).unwrap();
            let re = Vault::open(&bytes, &Credentials::password("p")).unwrap();
            let icons: Vec<_> = re.database().iter_all_custom_icons().collect();
            assert_eq!(icons.len(), 1, "test5 {label} after reopen must have 1 custom icon");
            assert_eq!(icons[0].data, icon_a, "test5 {label} icon bytes mismatch");
        }

        // Test 6: A and B alternate editing & syncing for 20 rounds.
        let mut remote2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut a2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();
        let mut b2 = Vault::open(&base_bytes, &Credentials::password("p")).unwrap();

        let mut it2 = Item::new(ItemKind::Login, "AltIconed");
        it2.password = "alt0".into();
        let t2 = it2.modified;
        let saved2 = b2.upsert_item_at(it2, Some(t2)).unwrap();
        {
            let mut em = b2.database_mut().entry_mut(EntryId::from(saved2.id)).unwrap();
            em.set_icon_custom_new(icon_a.clone());
        }
        remote2.merge_from(&b2);
        a2.merge_from(&remote2);

        for round in 1..=20 {
            let ts = t2 + Duration::seconds(round * 10);
            if round % 2 == 1 {
                let mut cur = a2.item(saved2.id).unwrap();
                cur.password = format!("a{round}");
                a2.upsert_item_at(cur, Some(ts)).unwrap();
                remote2.merge_from(&a2);
                b2.merge_from(&remote2);
            } else {
                let mut cur = b2.item(saved2.id).unwrap();
                cur.password = format!("b{round}");
                b2.upsert_item_at(cur, Some(ts)).unwrap();
                remote2.merge_from(&b2);
                a2.merge_from(&remote2);
            }
        }

        for (label, vault) in [("a2", &mut a2), ("b2", &mut b2), ("remote2", &mut remote2)] {
            assert_eq!(
                vault.database().iter_all_custom_icons().count(),
                1,
                "test6 {label} before reopen must have 1 custom icon"
            );
            let bytes = vault.save(&Credentials::password("p")).unwrap();
            let re = Vault::open(&bytes, &Credentials::password("p")).unwrap();
            let icons: Vec<_> = re.database().iter_all_custom_icons().collect();
            assert_eq!(icons.len(), 1, "test6 {label} after reopen must have 1 custom icon");
            assert_eq!(icons[0].data, icon_a, "test6 {label} icon bytes mismatch");
        }

        // Test 7: two distinct custom icons stay distinct with right data on each entry.
        let mut src = Vault::create_with_kdf("TwoIconsSrc", KdfParams::fast());
        let i1 = src.upsert_item(Item::new(ItemKind::Login, "Alpha")).unwrap();
        let i2 = src.upsert_item(Item::new(ItemKind::Login, "Beta")).unwrap();
        {
            let mut em = src.database_mut().entry_mut(EntryId::from(i1.id)).unwrap();
            em.set_icon_custom_new(icon_a.clone());
        }
        {
            let mut em = src.database_mut().entry_mut(EntryId::from(i2.id)).unwrap();
            em.set_icon_custom_new(icon_b.clone());
        }
        let mut dst = Vault::create_with_kdf("TwoIconsDst", KdfParams::fast());
        dst.merge_from(&src);
        assert_eq!(dst.database().iter_all_custom_icons().count(), 2);
        let dst_bytes = dst.save(&Credentials::password("p")).unwrap();
        let dst_re = Vault::open(&dst_bytes, &Credentials::password("p")).unwrap();
        assert_eq!(dst_re.database().iter_all_custom_icons().count(), 2);
        assert_eq!(
            dst_re.database().entry(EntryId::from(i1.id)).unwrap().custom_icon().unwrap().data,
            icon_a
        );
        assert_eq!(
            dst_re.database().entry(EntryId::from(i2.id)).unwrap().custom_icon().unwrap().data,
            icon_b
        );
    }
}
