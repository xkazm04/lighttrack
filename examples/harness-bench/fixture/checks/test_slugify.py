import unittest

from textkit.slug import slugify


class Slugify(unittest.TestCase):
    def test_words_are_joined_by_one_hyphen(self):
        self.assertEqual(slugify("Hello, World!"), "hello-world")
        self.assertEqual(slugify("a  --  b__c"), "a-b-c")

    def test_no_hyphen_at_either_end(self):
        self.assertEqual(slugify("  Leading and trailing.  "), "leading-and-trailing")
        self.assertEqual(slugify("  --  "), "")
        self.assertEqual(slugify(""), "")

    def test_digits_stay_and_case_goes(self):
        self.assertEqual(slugify("Release 2 Notes v10"), "release-2-notes-v10")

    def test_non_ascii_letters_are_separators(self):
        self.assertEqual(slugify("café au lait"), "caf-au-lait")


if __name__ == "__main__":
    unittest.main()
