#!/usr/bin/env python3
"""Compatible allocator entry point; implementation is packaged with c."""
import os
from pathlib import Path
import sys

repository = Path(__file__).resolve().parents[2]
if (repository / 'bin/card_allocator.py').is_file():
    sys.path.insert(0, str(repository / 'bin'))
    from card_allocator import *  # Keep historical Python imports compatible.
    if __name__ == '__main__':
        main(root=repository)
elif __name__ == '__main__':
    # A notes repository need not duplicate bin/. From an external store,
    # supply --root to identify the application checkout explicitly.
    os.execvp('c', ['c', 'allocator', *sys.argv[1:]])
