# Phase 10 area B: upstream hostile-file caps (branch `p4-sec-u`)

Findings in `docs/phase10/security/area-b-convert-supply.md`. Each cap is checked before the allocation or recursion it bounds; the file then fails to open or loses the one element, it does not abort. Registered in `patches/REGISTER.md` (category `memory`, `font` for U1, `pdf` for U2).

| Finding | Patch | Cap | Behaviour past the cap | Regression test |
|---|---|---|---|---|
| U1 wordcraft WOFF1 font | wordcraft/0940 | declared `totalSfntSize` and sum of table `origLength` <= 128 MiB, read from the header before `wuff` runs | `UserFontError::TooLarge`, the font is skipped | `fontdb::user::tests::a_woff1_declaring_a_huge_table_is_refused_before_decoding` |
| U8 ODT `text:s` | wordcraft/0941 | 4,000,000 spaces from `text:s` per document (`text:c` was already <= 1000) | the element adds nothing | `odt::tests::text_s_runs_are_capped_in_total` |
| U2 pdfcraft JPX | pdfcraft/0940 | width x height x (components + alpha) <= 2^27 samples, from the JPX header | image not decoded or drawn | `filter::jpx::tests::huge_jpx_headers_are_refused_before_decoding` |
| U4 pptx table | deckcraft/0940 | 10,000 cells (rows x padded width) per table | rows past the cap are dropped | `read::shapes::tests::a_table_of_empty_rows_is_capped` |
| U6 SmartArt | deckcraft/0941 | a drawing part already being read is refused; 1000 drawings per import | the frame is skipped | `read::shapes::tests::smartart_guard_refuses_cycles_and_floods` |
| U5 Sheets recalc | gridcraft/0940 | the dirty set is evaluated in dependency order (heap stack, areas up to 256 cells); nested `compute` is bounded by 512 KB of stack and depth 2000 | `#CIRC!` only for nesting through wide ranges or dynamic references | `recalc::tests::long_chains_compute_without_deep_recursion` (10,000-row running total both directions), `deep_wide_range_chain_does_not_overflow_the_stack` |
| U7 xlsx array formula | gridcraft/0941 | 1,000,000 cells over all array formulas of one sheet | the formula keeps its anchor cell only | `sheet_read::tests::array_formula_ranges_share_a_budget` |

Limits worth knowing: U5 keeps legitimate deep chains correct (a 10,000-row running total, written top-down or bottom-up, computes on a 1 MB stack); only nesting the ordering cannot unwind (reads of ranges wider than 256 cells, INDIRECT/OFFSET) is cut at 512 KB of stack and gives `#CIRC!`. Iterative calculation keeps row-major order. U2 and U7 are not covered by a file-level test: the JPX codestream and the xlsx element are too heavy to synthesise, so the size check is a separate function that is tested.
