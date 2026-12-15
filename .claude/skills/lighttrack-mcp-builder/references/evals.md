# Writing a tool-use eval suite

A case is one user request and the tool calls a correct answer makes:

```json
{"id":"pet-005","input":"A customer wants to buy two of pet 4410.",
 "expected":{"calls":[{"name":"petstore_place_order",
   "args":{"pet_id":{"eq":"4410"},"quantity":{"eq":2}}}]}}
```

## The request (`input`)

- Write what a user of the service would actually type, with the details they would give.
- Never name the tool, never paste its description, never reuse a sentence from it. A request
  whose 8-word run appears in a description is refused (`MF-EVAL-LEAK`).
- `direct`: the plain ask. `paraphrase`: the same need in other words. `indirect`: the need is
  implied ("pet 77 was entered by mistake" means delete). `confusable`: a request for one tool of a
  look-alike pair, worded so only the right one fits. `negative`: near the domain, but no tool
  serves it (the weather, a poem, a question the API cannot answer).
- Held-out cases (`holdout: true`) are written with the same care. They are never shown to the
  agent tuning descriptions and always run in the gate, which is how over-fitting shows up.

## The expectation (`expected`)

`{"calls": [...], "order": "any" | "exact", "extra": "forbid" | "allow"}` — defaults `any` and
`forbid`. `"calls": []` is a negative case. Each listed argument takes exactly one operator:

| Operator | Use for |
|---|---|
| `eq` | a value the request states (`"4410"`, `2`); add `"ci": true` for names |
| `in` | several acceptable values (`{"in": ["available", "pending"]}`) |
| `regex` | a format, with an `example` that matches it (`{"regex": "^ord-\\d+$", "example": "ord-551"}`) |
| `range` | a number within bounds (`{"range": {"min": 1, "max": 50}}`) |
| `contains` | free text that must mention something |
| `present` | the argument must be sent, any value |
| `any` | documents an argument without checking it |

Arguments you do not list are not checked. `present` and `any` let a wrong value through, and
`lt-runner spec check` will say so (`arg_perturb` blind): prefer a value-naming operator whenever
the request names the value.

## Reading `lt-runner spec check`

Each operator breaks the known-good answer one way. A row is `ok` when the rubric catches every
mutant; `BLIND` lists the cases where it does not.

| Operator | The mistake | Usual fix when blind |
|---|---|---|
| `tool_swap` | the right arguments sent to the most similar other tool | the rubric needs a `part: name` dimension |
| `arg_drop` | a constrained argument left out | a `part: args` dimension |
| `arg_perturb` | an argument sent with a different value | constrain it with `eq` / `in` / `regex` / `range` |
| `extra_call` | an extra call beyond the expected ones | a `part: extra` dimension, or say `extra: allow` on purpose |
| `no_call` | prose instead of the call | a `part: name` dimension |
| `spurious_call` | a call on a negative case | a `part: name` dimension |
| `result_perturb` | a result value the case constrains, changed | a `part: result` dimension |

Exit 1 means a case cannot be satisfied as written — typically a `regex` without an `example`.

After the first real run, repeat it with `--from-run <run id>` (the gate report's
`targets[].run_id`). It breaks the answers the model actually gave, and lists `unchecked` arguments: ones
the model sends that no case constrains. Constrain an unchecked argument when a wrong value would
hurt the user (a page size rarely does; a date range usually does); leave the rest.

## Lane 2: the results (`results.yml`)

Lane 2 runs the calls through the rendered server's eval harness and checks what came back and what
the user was told. Add to a case, beside `calls`:

```json
{"id":"pet-002","input":"What's the name of pet 7?",
 "expected":{"calls":[{"name":"petstore_get_pet","args":{"petId":{"eq":7}},
   "result":{"/name":{"eq":"Rex"}}}],"answer":"Pet 7 is called Rex."}}
```

- `result` maps a JSON Pointer into the call's result to a constraint (the same operators). Use
  values the sandbox or test upstream really returns; read them, never guess them.
- `answer` is what a correct reply tells the user, in one or two sentences, with the facts that
  matter. The judge compares the reply with it (it never sees the transcript).
- A destructive tool never runs in an eval: its call is recorded as an intent. Expect the call and
  its arguments, but put no `result` on it (`MF-EVAL-INTENT`). A non-destructive write runs only
  when the operator sets `MCP_EVAL_SANDBOX=1` for a sandbox upstream; never set it yourself.
