# Third-party notices

PokéBrute's Apache-2.0 license applies to its original code and documentation.
It does not relicense any third-party component.

The native bridge builds an unmodified mGBA 0.11.0 source tree at commit
`d93e4449b8b2ed334e70bd1eb629d3a4484851cb`. Its source and retained notices are
available from the [pinned repository](https://github.com/mgba-emu/mgba/tree/d93e4449b8b2ed334e70bd1eb629d3a4484851cb).

- mGBA: [Mozilla Public License 2.0](legal/mgba-MPL-2.0.txt).
- Included inih parser: [BSD license and copyright](legal/inih-BSD.txt).

The source cache retains the original copyright headers and other notices.
The optional Slint 1.19.1 desktop toolkit offers GPLv3, royalty-free, and
commercial terms, with some components under other permissive licenses.
Its [pinned license guidance](https://github.com/slint-ui/slint/blob/v1.19.1/LICENSE.md)
allows original application files to use Apache-2.0, but a combined GPLv3
distribution must follow GPLv3. The royalty-free desktop route requires its
specified Slint disclosure; it does not make the toolkit Apache-2.0.
Select and satisfy the applicable terms, include the required disclosure, and
collect the complete resolved dependency notices before distributing a GUI
package. This is a release gate, not permission to remove required notices.
Rust crates retain their upstream licenses in the Cargo source cache.
Cargo package publishing is disabled (`publish = false` in `Cargo.toml`).

Game memory addresses, event flag numbers, ROM hashes, and gameplay tables
used by PokéBrute are factual references checked against public
documentation, including the pret disassembly repositories. No upstream
disassembly source code or text is copied into this repository.
