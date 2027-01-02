#!/usr/bin/env python3
"""Checks visual.py without building or drawing anything: python3 scripts/visual_test.py"""

from pathlib import Path
import re
import tempfile
import unittest

import visual
from visual import Picture, View


RED, BLUE = bytes((255, 0, 0, 255)), bytes((0, 0, 255, 255))


def plain(width, height, color=RED):
    return Picture(width, height, [color * width for _ in range(height)])


def view(name, **settings):
    return View(**dict(name=name, scene=name, size='4x3', reference='r') | settings)


def filtered(kind, line, above):
    """What a PNG encoder writes for `line` with the row filter `kind`."""
    out = bytearray()
    for i, value in enumerate(line):
        left, up = line[i - 4] if i > 3 else 0, above[i]
        corner = above[i - 4] if i > 3 else 0
        nearest = min((left, up, corner), key=lambda v: abs(left + up - corner - v))
        out.append((value - (0, left, up, (left + up) // 2, nearest)[kind]) & 255)
    return bytes(out)


class Pictures(unittest.TestCase):
    def test_every_row_filter_is_undone(self):
        above = bytes(i * 37 % 256 for i in range(32))
        line = bytes(i * i * 11 % 256 for i in range(32))
        for kind in range(5):
            self.assertEqual(visual.unfilter(kind, filtered(kind, line, above), above), line, kind)

    def test_a_picture_survives_being_written_and_read(self):
        picture = Picture(3, 2, [RED + BLUE + RED, BLUE * 3])
        self.assertEqual(visual.decode(visual.encode(picture)), picture)

    def test_broken_pictures_are_refused(self):
        whole = visual.encode(plain(2, 2))
        for data in (b'', b'GIF89a', whole[:8], whole.replace(b'\x08\x06\0\0\0', b'\x08\x02\0\0\0')):
            with self.assertRaises(ValueError):
                visual.decode(data)

    def test_equal_pictures_have_no_difference(self):
        self.assertIsNone(visual.difference(plain(4, 3), plain(4, 3)))

    def test_one_pixel_is_found_and_marked(self):
        after = plain(4, 3)
        after.rows[1] = RED * 2 + bytes((254, 0, 0, 255)) + RED
        change, marked = visual.difference(plain(4, 3), after)
        self.assertEqual((change.pixels, change.total, change.box), (1, 12, (2, 1, 3, 2)))
        self.assertEqual(marked.rows[1][8:12], visual.MARK)
        self.assertEqual(sum(row.count(visual.MARK) for row in marked.rows), 1)

    def test_a_larger_picture_differs_where_it_grew(self):
        for before, after in ((plain(4, 3), plain(5, 3)), (plain(5, 3), plain(4, 3))):
            change, marked = visual.difference(before, after)
            self.assertEqual((change.pixels, change.box), (3, (4, 0, 5, 3)))
            self.assertEqual((marked.width, marked.height), (5, 3))


class Judging(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)

    def judge(self, before, after, failed=()):
        """`before` and `after` are pictures by view; those in `failed` couldn't be drawn."""
        sides = []
        for side, pictures in (('before', before), ('after', after)):
            (self.out / side).mkdir()
            for name, picture in pictures.items():
                if (side, name) not in failed:
                    (self.out / side / f'{name}.png').write_bytes(visual.encode(picture))
            sides.append({name: 'crashed' if (side, name) in failed else None for name in pictures})
        views = [{name: view(name) for name in pictures} for pictures in (before, after)]
        return visual.judge(*views, *sides, self.out)

    def test_each_view_is_told_apart(self):
        results = self.judge(
            {'same': plain(4, 3), 'moved': plain(4, 3), 'gone': plain(4, 3), 'broken': plain(4, 3)},
            {'same': plain(4, 3), 'moved': plain(4, 3, BLUE), 'new': plain(4, 3), 'broken': plain(4, 3)},
            failed={('after', 'broken')})
        self.assertEqual([(r.status, r.view.name, list(r.pictures)) for r in results], [
            ('failed', 'broken', ['before']),
            ('changed', 'moved', ['before', 'after', 'difference']),
            ('added', 'new', ['after']),
            ('removed', 'gone', ['before']),
            ('unchanged', 'same', []),
        ])
        self.assertIn('12 pixels (100.00%)', results[1].note)
        self.assertEqual(visual.count(results), '1 failed, 1 changed, 1 added, 1 removed, 1 unchanged')

    def test_a_base_that_could_not_be_drawn_is_no_failure_of_the_change(self):
        result, = self.judge({'a': plain(4, 3)}, {'a': plain(4, 3)}, failed={('before', 'a')})
        self.assertEqual(result.status, 'added')
        self.assertIn('crashed', result.note)

    def test_the_page_needs_nothing_else(self):
        results = self.judge({'a': plain(4, 3)}, {'a': plain(4, 3, BLUE)})
        about = dict(title='<Article>', url='https://example.com', edited='2026', read='2027', shows='x', differs='y')
        page = visual.page('A & B', ['fact'], results, {'r': about})
        self.assertEqual(page.count('src="data:image/png;base64,'), 3)
        self.assertEqual(len(re.findall(r'\ssrc=|<link|@import|url\(', page)), 3)
        self.assertIn('A &amp; B', page)
        self.assertIn('&lt;Article&gt;', page)


class Manifest(unittest.TestCase):
    def setUp(self):
        self.views, _ = visual.read_views((visual.ROOT / visual.MANIFEST).read_text())

    def used(self, setting):
        return {getattr(v, setting) for v in self.views.values()}

    def test_it_covers_every_theme_density_and_width(self):
        config = (visual.ROOT / 'src/config.rs').read_text()
        names = re.findall(r'^    (\w+),$', re.search(r'pub enum Mode \{(.*?)\n\}', config, re.S)[1], re.M)
        themes = {re.sub(r'(?<!^)(?=[A-Z])', '-', name).lower() for name in names}
        self.assertEqual(self.used('theme'), themes)
        self.assertEqual(self.used('density'), {'compact', 'default', 'spacious'})
        self.assertEqual(self.used('compact_messages'), {False, True})
        self.assertEqual(self.used('size'), {'1280x800', '360x700'})
        self.assertEqual(self.used('language'), {'en', 'es'})

    def test_its_scenes_exist(self):
        listed = re.findall(r'^    \("([\w-]+)", ', (visual.ROOT / 'src/app/scenes.rs').read_text(), re.M)
        self.assertLessEqual(self.used('scene'), set(listed))

    def test_mistakes_are_named(self):
        entry = '{"name": "a", "scene": "main", "size": "1x1", "reference": "r"%s}'
        for views, problem in (
            (entry % ', "colour": 1', 'unknown colour'),
            (entry % '' + ',' + entry % '', 'listed twice'),
            ('{"name": "a"}', 'no reference, scene, size'),
            (entry.replace('"r"', '"s"') % '', 'no reference s'),
        ):
            with self.assertRaisesRegex(ValueError, problem):
                visual.read_views('{"references": {"r": {}}, "views": [' + views + ']}')


if __name__ == '__main__':
    unittest.main()
