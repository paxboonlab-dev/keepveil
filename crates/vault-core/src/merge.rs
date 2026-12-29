//! Two-way merge with KeePass "Synchronize" semantics (architecture doc section 4).
//!
//! Both vaults are compared by uuid. The newer modification time wins; the loser is kept in the
//! entry's history. An object missing on one side is treated as deleted only if the other side
//! recorded its deletion *after* the surviving copy was last modified.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Folder, Item};
use crate::vault::Vault;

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
    for oi in other.items() {
        match local.item(oi.id) {
            Some(li) => {
                if items_equal(&li, &oi) {
                    continue;
                }
                report.conflicts_resolved += 1;
                if oi.modified > li.modified {
                    let mut ni = oi.clone();
                    if ni.folder.is_some_and(|f| local.folder(f).is_none()) {
                        ni.folder = None;
                    }
                    if local.upsert_item_at(ni, Some(oi.modified)).is_ok() {
                        report.updated += 1;
                    }
                }
            }
            None => {
                if deleted_after(&local_del, oi.id, oi.modified) {
                    continue;
                }
                let folder = oi.folder.filter(|f| local.folder(*f).is_some());
                if local.copy_item_from(other, oi.id, folder, oi.deleted).is_ok() {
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

/// Equality ignoring `last_used` (usage bookkeeping is not worth a conflict).
fn items_equal(a: &Item, b: &Item) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.last_used = None;
    b.last_used = None;
    a == b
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
}
