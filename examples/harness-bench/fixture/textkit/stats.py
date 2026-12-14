"""Summary statistics."""


def median(values: list[float]) -> float:
    """The middle value of `values`."""
    # Task `median`: wrong for an even count, obscure on an empty list, and sorts in place.
    values.sort()
    return values[len(values) // 2]
