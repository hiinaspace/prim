#!/usr/bin/env python3
"""Tests for tools/owned_dir.py: the output-directory guard shared by the packers and test harness.
Each case is a way an earlier guard deleted something it did not make. Run: python3 tools/test-owned-dir.py"""
import os, sys, tempfile, unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_dir as od


def fill(d: Path):
    (d / "engine").mkdir()
    (d / "engine/prim-engine").write_text("x")
    (d / "prim").write_text("y")
    (d / "link").symlink_to("/etc")


class T(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.base = Path(self.tmp.name)
        self.out = self.base / "out"

    def tearDown(self):
        self.tmp.cleanup()

    def made(self):
        d = od.claim(self.out)
        fill(d)
        od.seal(d)
        return d

    def test_a_fresh_directory_is_claimed_and_a_finished_one_is_cleared_again(self):
        d = self.made()
        d2 = od.claim(self.out)
        self.assertEqual([p for p in d2.iterdir() if p.name != od.MANIFEST], [])
        self.assertTrue(Path("/etc").exists())  # the symlink was removed, not followed

    def test_a_sealed_directory_that_gained_an_unrelated_file_is_refused_and_untouched(self):
        d = self.made()
        (d / "mine.txt").write_text("not yours")
        with self.assertRaises(od.Refuse) as e:
            od.claim(self.out)
        self.assertIn("mine.txt", str(e.exception))
        self.assertTrue((d / "mine.txt").exists() and (d / "prim").exists(), "nothing may be deleted on refusal")

    def test_an_unrelated_file_inside_a_directory_the_tool_made_is_refused(self):
        d = self.made()
        (d / "engine/photos.zip").write_text("precious")
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertTrue((d / "engine/photos.zip").exists())

    def test_a_directory_swapped_for_a_symlink_is_not_followed(self):
        d = self.made()
        victim = self.base / "victim"
        victim.mkdir()
        (victim / "keep").write_text("1")
        import shutil
        shutil.rmtree(d / "engine")
        (d / "engine").symlink_to(victim)
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertTrue((victim / "keep").exists())

    def test_a_file_replaced_by_another_file_under_the_same_name_is_not_deleted(self):
        d = self.made()
        (d / "prim").unlink()
        (d / "prim").write_text("somebody else's, with different content and size")
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertEqual((d / "prim").read_text(), "somebody else's, with different content and size")
        self.assertTrue((d / "engine/prim-engine").exists(), "nothing at all may be deleted on refusal")

    def test_a_same_size_replacement_is_still_a_different_file(self):
        d = self.made()
        (d / "prim").unlink()
        (d / "prim").write_text("z")  # same size as the original "y", different inode
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertEqual((d / "prim").read_text(), "z")

    def test_a_manifest_symlink_is_replaced_not_written_through(self):
        victim = self.base / "victim.txt"
        victim.write_text("precious")
        self.out.mkdir()
        od.manifest_of(self.out).symlink_to(victim)
        d = od.claim(self.out)
        self.assertEqual(victim.read_text(), "precious")
        od.seal(d)
        self.assertEqual(victim.read_text(), "precious")
        self.assertFalse(od.manifest_of(self.out).is_symlink())

    def test_a_sibling_file_named_like_the_old_record_is_never_touched(self):
        """Finding: the record used to sit beside the directory as `<name>.owned.json`, so a user's own
        file of that name was read as the record, and overwritten by the next run."""
        mine = self.base / "out.owned.json"
        mine.write_text("my own notes")
        d = self.made()
        self.assertEqual(mine.read_text(), "my own notes")
        od.claim(self.out)
        od.record(self.out)
        self.assertEqual(mine.read_text(), "my own notes")
        self.assertTrue(od.manifest_of(self.out).parent == self.out, "the record is inside the directory")
        # and a directory with only that sibling is a new directory, not a claimed one
        other = self.base / "other"
        other.mkdir()
        (other / "x").write_text("1")
        (self.base / "other.owned.json").write_text(od.manifest_of(self.out).read_text())
        with self.assertRaises(od.Refuse):
            od.claim(other)
        self.assertTrue((other / "x").exists())

    def test_what_was_recorded_as_it_was_made_can_be_cleared_after_a_kill(self):
        """A run killed part-way (never reaching its final record) leaves a directory whose recorded
        outputs are still known; only a file made after the last record makes the next run refuse."""
        d = od.claim(self.out)
        (d / "prim").write_text("y")
        od.record(d)
        (d / "engine").mkdir()
        (d / "engine/prim-engine").write_text("x")
        od.record(d)
        # killed here: nothing more written
        d2 = od.claim(self.out)
        self.assertEqual([p for p in d2.iterdir() if p.name != od.MANIFEST], [])
        (d2 / "early").write_text("1")
        od.record(d2)
        (d2 / "late").write_text("1")  # made after the last record, then killed
        with self.assertRaises(od.Refuse) as e:
            od.claim(self.out)
        self.assertIn("late", str(e.exception))
        self.assertTrue((d2 / "late").exists())

    def test_the_directory_is_private_while_a_run_fills_it(self):
        d = od.claim(self.out)
        self.assertEqual(d.stat().st_mode & 0o777, 0o700)

    def test_files_of_another_user_are_not_adopted_when_sealing(self):
        d = od.claim(self.out)
        fill(d)
        real = os.getuid
        os.getuid = lambda: real() + 1  # every entry now looks foreign
        try:
            with self.assertRaises(od.Refuse):
                od.seal(d)
        finally:
            os.getuid = real
        with self.assertRaises(od.Refuse):  # still unsealed, so never cleared
            od.claim(self.out)

    def test_a_non_empty_directory_nobody_made_is_refused(self):
        self.out.mkdir()
        (self.out / "notes").write_text("1")
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertTrue((self.out / "notes").exists())

    def test_a_record_copied_to_another_directory_does_not_authorise_it(self):
        # One plain file, hard-linked into the other directory: same name, same inode, same size and
        # time, so only the directory's own identity can tell the two apart.
        d = od.claim(self.out)
        (d / "prim").write_text("y")
        od.seal(d)
        other = self.base / "other"
        other.mkdir()
        os.link(d / "prim", other / "prim")
        od.manifest_of(other).write_text(od.manifest_of(self.out).read_text())
        with self.assertRaises(od.Refuse):
            od.claim(other)
        self.assertTrue((other / "prim").exists())

    def test_a_run_that_never_finished_is_not_cleared(self):
        d = od.claim(self.out)  # claimed, never sealed
        fill(d)
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertTrue((d / "prim").exists())

    def test_an_unreadable_record_fails_closed(self):
        d = self.made()
        od.manifest_of(d).write_text("{not json")
        with self.assertRaises(od.Refuse):
            od.claim(self.out)
        self.assertTrue((d / "prim").exists())

    def test_a_directory_holding_only_a_record_somebody_else_wrote_is_refused_and_untouched(self):
        for text in ["not json at all", '{"version": 1, "paths": {}}', '{"version": 3, "sealed": true, "identity": [1, 2], "paths": {}}', '[]']:
            d = self.base / "other"
            d.mkdir()
            m = d / od.MANIFEST
            m.write_text(text)
            with self.assertRaises(od.Refuse):
                od.claim(d)
            self.assertEqual(m.read_text(), text, text)
            m.unlink()
            d.rmdir()

    def test_a_directory_claimed_by_a_run_that_made_nothing_is_claimed_again(self):
        d = od.claim(self.out)
        self.assertEqual(od.claim(self.out), d)

    def test_places_that_are_never_output_directories(self):
        for bad in (Path("/"), Path.home()):
            with self.assertRaises(od.Refuse):
                od.claim(bad)
        repo = self.base / "repo"
        (repo / ".git").mkdir(parents=True)
        with self.assertRaises(od.Refuse):
            od.claim(repo)
        link = self.base / "ln"
        link.symlink_to(self.base)
        with self.assertRaises(od.Refuse):
            od.claim(link)

    def test_keep_away_covers_the_directory_its_parents_and_its_children(self):
        friends = self.base / "friends/releases"
        friends.mkdir(parents=True)
        for p in (friends, friends.parent, friends / "x"):
            with self.assertRaises(od.Refuse):
                od.claim(p, keep_away=[friends])

    def test_not_holding_allows_a_directory_inside_but_not_the_tree_itself(self):
        tree = self.base / "tree"
        (tree / "dist").mkdir(parents=True)
        od.claim(tree / "dist", not_holding=[tree])
        for p in (tree, self.base):
            with self.assertRaises(od.Refuse):
                od.claim(p, not_holding=[tree])


if __name__ == "__main__":
    unittest.main()
