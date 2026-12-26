# Fitting craft and caveats

## Controls and engagement assumptions

- Start from the player's original fit as the control, and state the pilot, target and engagement assumptions that shape the recommendation (especially when using a preset pilot like All 5).
- Change one variable at a time when isolating a trade-off, or clearly label a combined refit.
- For application comparisons (ammo, webs, painters, tracking), hold target signature, speed, angle, resistances and range fixed, then check whether the ranking flips across the expected engagement envelope.

## Hidden trade-offs to check

- **Damage mix:** Equal paper DPS can hide a shift in EM/thermal/kinetic/explosive proportions or loaded charges.
- **Burst vs. sustained:** Check whether reload, overheat, spool-up or capacitor endurance changes the winner.
- **Flyability:** Check `missing_skills`, `fitting_issues` and resource margins before ranking. Separate a fit the player can fly today from one that needs training, implants or a larger budget.
- **Effective settings:** When comparing captured fits, check whether a different pilot, reload setting, security status or implant source explains an apparent gain.

## Graphs, fleets and projections

- **Range vs. time graphs:** Keep axes, units, marker ranges and target settings explicit. A range graph can inherit a captured target and resistances, while a time graph expects resolved values explicitly.
- **Saved Pyfa graph switches:** When reproducing Pyfa's Damage Stats or Application Profile, carry the profile's saved switches from `inspect_pyfa_preferences` explicitly — omitted drone or resistance controls can differ from Pyfa defaults.
- **Projected revisions:** Keep an unprojected parent revision for local edits, exports and saving — projected revisions cannot be saved.
- Vary one directed pair with `fleet.range_sweep` and read `metrics.by_range` on the recipient. Keep the other links and the baseline distances fixed.
- **Fleet swaps:** Check spool, reload, range, impedance and diminishing returns before attributing a fleet difference to a hull or module swap.

## Prices and MultiBuy

- **Network boundary:** `estimate_fit_price` with caller quotes or `pyfa_cache` stays offline. `resolve_market_quotes` can contact external market providers — check profile network/proxy settings and player intent before refreshing online.
- **Zero prices:** A caller-supplied `0` ISK is a known price; cached or provider `0` values mean unavailable.
- **Cargo vs. magazines:** Ordinary price estimates count ammunition in cargo; MultiBuy can also include loaded magazines. When materializing a `plan_saved_fit_purchase` replacement, inspect the resulting child's cargo and reprice with the same quotes.

## Presenting results

- Report the exact changes from the control, measured differences with units, deciding trade-offs, and any failed, omitted or unsupported cells.
- Distinguish verified measurements from untested suggestions.
- When range or time curves drive the decision, consider plotting them visually so crossover points and falloff are obvious.
