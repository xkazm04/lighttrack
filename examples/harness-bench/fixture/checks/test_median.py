import unittest

from textkit.stats import median


class Median(unittest.TestCase):
    def test_odd_count_is_the_middle_value(self):
        self.assertEqual(median([5, 1, 3]), 3)
        self.assertEqual(median([7]), 7)

    def test_even_count_is_the_mean_of_the_two_middle_values(self):
        self.assertEqual(median([4, 1, 3, 2]), 2.5)
        self.assertEqual(median([10, 20]), 15)

    def test_empty_input_raises_value_error(self):
        with self.assertRaises(ValueError):
            median([])

    def test_the_callers_list_is_left_as_it_was(self):
        values = [3, 1, 2]
        median(values)
        self.assertEqual(values, [3, 1, 2])


if __name__ == "__main__":
    unittest.main()
