# What’s Changed in the Linux desktop

## User question

Which apps, destinations and ports appeared in my recorded activity since the previous period? Which apps were repeatedly denied, and what rule would match a concrete example?

## Approach

1. Reuse the authenticated history reader with a separate long-lived desktop history controller. Only read after the user opens the page with history enabled. Never enable recording implicitly or bypass the bridge. Stop paging on exit or failure and discard results when history becomes invalid.
2. Freeze the upper bound at the start of each comparison. Offer rolling 24-hour, 7-day and 30-day windows with equally long preceding baselines. Assign a record at the shared boundary to the recent window only. Bound page reads, retained samples and results. Show when retention, missing evidence or limits constrain a comparison.
3. Compare recorded executable paths, destinations per executable, and protocol and port pairs per executable. Require usable earlier evidence before describing a difference. Count repeated denials separately. A new observation cannot establish a software update or explain its cause.
4. Show the findings on a dedicated Kirigami page. Let the user review a finding, inspect matching examples and open an editable rule draft for one example. Keep review state only for this comparison. Do not apply policy automatically or persist another copy of history.
5. Verify time boundaries, repeated records, absent baselines, gaps, input bounds and pagination with fixtures. Test navigation, plain-text rendering of untrusted data, rule draft scope, invalidation and disconnected or older bridges. Check the GUI suite, Clippy, independent review and CI before merging.
