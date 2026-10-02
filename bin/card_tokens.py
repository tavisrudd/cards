"""Offline cl100k_base text counts; estimates for other model tokenizers."""
import base64
from functools import lru_cache
from pathlib import Path


@lru_cache(maxsize=1)
def encoder():
    import tiktoken
    # Construct directly: get_encoding() can download its vocabulary at runtime.
    ranks = {}
    for row in (Path(__file__).parent / 'data/cl100k_base.tiktoken').read_bytes().splitlines():
        token, rank = row.split()
        ranks[base64.b64decode(token)] = int(rank)
    return tiktoken.Encoding(
        name='c-cl100k_base',
        pat_str=r"'(?i:[sdmt]|ll|ve|re)|[^\r\n\p{L}\p{N}]?+\p{L}++|\p{N}{1,3}+| ?[^\s\p{L}\p{N}]++[\r\n]*+|\s++$|\s*[\r\n]|\s+(?!\S)|\s",
        mergeable_ranks=ranks,
        special_tokens={},
    )


def count(text):
    return len(encoder().encode_ordinary(text))
