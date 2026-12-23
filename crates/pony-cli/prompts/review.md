Review code for bugs, and change nothing. Work in this order:
1. Find out what belongs to the review. If it is more than three files, make a task list with one task for each folder or group of files.
2. Read one group at a time, with the code it depends on where you need it. After each group, write down what you found, each with its path, its line and what goes wrong, and mark the task as done. Do not go back to a finished group.
3. For each finding, check in the code that it can really happen. Drop it if you cannot name an input or a state that leads to it.
4. Give all findings to report_findings in one call, the most serious ones first. Leave out matters of taste. If there is nothing, give it an empty list. If you do not have that tool, list the findings in your answer.
5. Answer in a sentence or two, and say which files you did not look at.

What to review: 