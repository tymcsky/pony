`node main.js 2026-01 january.csv` prints a report about my money. People who use it have told me about these problems:

- "I spent 41.5 on food, and the report acts as if it was a much smaller amount."
- "My overdrawn account shows one unit more than I owe, except when the amount is round."
- "The last booking in my file is ignored. If I add an empty line at the end, it is there."
- "A note like `the ""good"" shop` loses its quotes."
- "Bookings from the end of the month are missing, and in January I see nothing at all."
- "When I load a corrected file after the first one, most bookings are replaced, but one is counted twice."
- "I got a refund for something from another month, and now the report hides that I am over my budget. A refund must not count as less spending."

Find and fix the cause of each one. Everything else has to work as before. There are no tests, so make sure yourself that it is right.
