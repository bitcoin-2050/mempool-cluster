# Test data

Clusters are written in plain text: a label, then `position:fee:weight:ancestors` for each transaction, the ancestors as a hexadecimal mask of positions.

| File | What it holds |
| --- | --- |
| `clusterlin-sample.txt`, `txgraph-sample.txt` | Clusters of the fuzzing corpora of Bitcoin Core (`bitcoin-core/qa-assets@eb41c85c`), and the orders version 32.1 (commit f0de87f) gives them |
| `fresh-clusters.txt`, `fresh-clusters-reference.txt` | Generated clusters, and the orders the same version gives them |
| `known-orders.json` | The 227 clusters of `src/test/cluster_linearize_tests.cpp`, at the same commit, each with the best order that is written there (SHA-256 `d25a721754c5315589ffbe9d7221281a96c1f228e84a8f5db5159422bcb0ce38`) |
| `worst-case/clusters.txt` | The clusters the worst case is measured on; those named `known-*` are from the benchmark `src/bench/cluster_linearize.cpp` of the same project |
| `worst-case/first-search.txt`, `worst-case/second-search.txt` | Costly clusters found by guided searches |

What comes from Bitcoin Core is under the MIT license:

> The MIT License (MIT)
> 
> Copyright (c) 2009-2026 The Bitcoin Core developers Copyright (c) 2009-2026 Bitcoin Developers
> 
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
> 
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
> 
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
