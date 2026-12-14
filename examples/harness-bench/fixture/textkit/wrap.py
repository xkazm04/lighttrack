"""Line wrapping."""


def wrap(text: str, width: int) -> list[str]:
    """Split `text` into lines of at most `width` characters."""
    # Task `wrap`: this cuts through the middle of words.
    return [text[i : i + width] for i in range(0, len(text), width)]
