Write formula.js, which exports `evaluate(text, variables = {})`. It works out a formula and returns its value. Use no packages, and neither `eval` nor `Function`.

- Values are numbers (`2`, `0.5`, `.5`, `1e3`), texts in double quotes, `true` and `false`.
- In a text, `\"` is a quote, `\\` a backslash and `\n` a line break.
- Operators, from the strongest to the weakest:
  1. `^` for powers, which goes from right to left: `2^3^2` is 512
  2. the sign `-` in front of a value, which is weaker than `^`: `-2^2` is -4. An exponent can have a sign: `2^-1` is 0.5
  3. `*`, `/` and `%`
  4. `+` and `-`. `+` also joins two texts
  5. `<`, `<=`, `>`, `>=`
  6. `==` and `!=`. Values of different types are never equal
  7. `not`
  8. `and`
  9. `or`
  10. `a ? b : c`, which goes from right to left
- `and`, `or` and `? :` do not work out a part that they do not need, so `false and 1/0 == 1` is `false`.
- Names such as `price` or `order.total` come from `variables`. A dot goes into an object.
- Functions: `min` and `max` with one or more numbers, `round(x)` and `round(x, digits)`, `len(text)`, and `if(condition, a, b)`, which only works out the part that it needs. Functions and variables can have the same name.
- Every problem throws a `FormulaError`, which formula.js exports too. Its `position` is the index in the text where the problem starts, counted from 0:
  - text that does not fit the rules: the first sign that does not fit, or the length of the text if something is missing at the end. A text in quotes without its end counts from its opening quote
  - a name or function that does not exist: the start of the name. Things that every object in JavaScript has, such as `constructor`, do not exist
  - a wrong type or a division by zero: the operator, or the start of the function's name. Nothing is converted, so `1 + "a"`, `not 1` and `1 ? 2 : 3` are errors
  - a wrong number of values for a function: the start of its name
