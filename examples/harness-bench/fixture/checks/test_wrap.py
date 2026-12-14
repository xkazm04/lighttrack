import unittest

from textkit.wrap import wrap


class Wrap(unittest.TestCase):
    def test_lines_break_between_words(self):
        self.assertEqual(
            wrap("the quick brown fox jumps", 10),
            ["the quick", "brown fox", "jumps"],
        )

    def test_a_line_is_filled_exactly_when_the_words_fit(self):
        self.assertEqual(wrap("ab cd ef", 5), ["ab cd", "ef"])

    def test_a_long_word_keeps_its_own_line_uncut(self):
        self.assertEqual(wrap("a extraordinarily b", 5), ["a", "extraordinarily", "b"])

    def test_whitespace_runs_collapse(self):
        self.assertEqual(wrap("  one \n two\tthree  ", 7), ["one two", "three"])

    def test_nothing_in_nothing_out(self):
        self.assertEqual(wrap("", 10), [])
        self.assertEqual(wrap("   ", 10), [])


if __name__ == "__main__":
    unittest.main()
