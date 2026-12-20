//! The four guided MCP prompts.
//!
//! Prompts are server-provided workflow templates: `prompts/list` advertises
//! their arguments and `prompts/get` renders a single user message that walks
//! an agent through the correct tool sequence with the right evidence
//! discipline.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::error::RpcError;

/// One prompt argument.
#[derive(Debug, Clone)]
pub struct PromptArgument {
    /// Argument name.
    pub name: &'static str,
    /// What the argument means.
    pub description: &'static str,
    /// Whether the client must supply it.
    pub required: bool,
    /// Default used when an optional argument is omitted.
    pub default: Option<&'static str>,
}

/// One guided prompt.
#[derive(Debug, Clone)]
pub struct PromptSpec {
    /// Canonical prompt name.
    pub name: &'static str,
    /// Short display title.
    pub title: &'static str,
    /// What the workflow does.
    pub description: &'static str,
    /// Accepted arguments.
    pub arguments: Vec<PromptArgument>,
}

/// All guided prompts.
pub fn prompt_specs() -> Vec<PromptSpec> {
    vec![
        PromptSpec {
            name: "investigate_problem",
            title: "Investigate a mathematical problem",
            description: "Guided investigation of a problem statement with structural analysis, representation search, invariant discovery, seeded experiments and prior knowledge retrieval, ending in an evidence-graded summary.",
            arguments: vec![
                PromptArgument {
                    name: "problem",
                    description: "The mathematical problem or expression to investigate.",
                    required: true,
                    default: None,
                },
                PromptArgument {
                    name: "domain",
                    description: "Domain hint (auto, expression, equation, sequence, recurrence, matrix, graph, set_relation, combinatorics).",
                    required: false,
                    default: Some("auto"),
                },
                PromptArgument {
                    name: "depth",
                    description: "Search depth for representation discovery.",
                    required: false,
                    default: Some("2"),
                },
            ],
        },
        PromptSpec {
            name: "discover_and_verify_invariant",
            title: "Discover and verify an invariant",
            description: "Discover an invariant for a dynamical, matrix, graph or algebraic system, stress-test it with experiments and conjecture attacks, then verify it in Lean 4.",
            arguments: vec![
                PromptArgument {
                    name: "system_description",
                    description: "Description of the system (states, transitions, matrix, graph edges or algebraic relation).",
                    required: true,
                    default: None,
                },
                PromptArgument {
                    name: "system_type",
                    description: "One of transition, recurrence, matrix, graph, algebraic.",
                    required: false,
                    default: Some("transition"),
                },
                PromptArgument {
                    name: "max_degree",
                    description: "Polynomial degree bound for invariant discovery.",
                    required: false,
                    default: Some("2"),
                },
            ],
        },
        PromptSpec {
            name: "refute_or_repair_conjecture",
            title: "Refute or repair a conjecture",
            description: "Attack a conjecture with boundary cases, seeded trials and bounded search, then either record a minimal counterexample or repair the statement and re-test it.",
            arguments: vec![
                PromptArgument {
                    name: "conjecture",
                    description: "The conjecture statement to attack.",
                    required: true,
                    default: None,
                },
                PromptArgument {
                    name: "domain",
                    description: "Domain of quantification (integers, naturals, reals, algebra, graph, matrix).",
                    required: false,
                    default: Some("integers"),
                },
                PromptArgument {
                    name: "variables",
                    description: "Comma-separated free variables; inferred when empty.",
                    required: false,
                    default: Some(""),
                },
            ],
        },
        PromptSpec {
            name: "formalize_and_verify_lean4",
            title: "Formalize and verify in Lean 4",
            description: "Turn an informal statement into a Lean 4 theorem, decompose it, run the 4-stage kernel audit and only promote to VERIFIED_KNOWLEDGE when the artifact passes.",
            arguments: vec![
                PromptArgument {
                    name: "statement",
                    description: "The informal mathematical statement to formalize.",
                    required: true,
                    default: None,
                },
                PromptArgument {
                    name: "theorem_name",
                    description: "Lean theorem name to declare and verify.",
                    required: false,
                    default: Some("main_theorem"),
                },
            ],
        },
    ]
}

/// `prompts/list` payload.
pub fn prompt_list_json() -> Value {
    let prompts: Vec<Value> = prompt_specs()
        .into_iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "title": spec.title,
                "description": spec.description,
                "arguments": spec.arguments.iter().map(|argument| json!({
                    "name": argument.name,
                    "description": argument.description,
                    "required": argument.required,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"prompts": prompts})
}

fn argument_value(values: &BTreeMap<String, String>, name: &str) -> String {
    values.get(name).cloned().unwrap_or_default()
}

fn render(name: &str, values: &BTreeMap<String, String>) -> String {
    match name {
        "investigate_problem" => format!(
            "You are investigating a mathematical problem with the MathMind MCP server.\n\
             Problem: {problem}\n\
             Domain hint: {domain}\n\
             Search depth: {depth}\n\n\
             Work through these steps and keep every conclusion attributable:\n\
             1. Call analyze_structure on the problem (pass the domain hint) to obtain the canonical form, structural fingerprint and symmetries.\n\
             2. Call search_representations with max_depth set to the search depth to look for tractable algebraic, variable-change, recurrence, matrix or graph forms.\n\
             3. Call knowledge_query for related stored results before doing new work; cite hits by id and tier and never treat CANDIDATE items as verified.\n\
             4. If a transition system, matrix, graph or algebraic relation is involved, call discover_invariants with the matching system_type.\n\
             5. Call experiment (symbolic_sweep or bounded_exhaustive) to gather seeded evidence for every conjecture you form; record the seed you used.\n\
             6. If a claim looks provable, call generate_intermediate_lemmas and then verify_lean before calling it proved.\n\n\
             Final answer format: (a) exact structural facts, (b) computational evidence with seeds and bounds, (c) open questions. Never label a claim VERIFIED without a passing verify_lean artifact.",
            problem = argument_value(values, "problem"),
            domain = argument_value(values, "domain"),
            depth = argument_value(values, "depth"),
        ),
        "discover_and_verify_invariant" => format!(
            "You are hunting for an invariant with the MathMind MCP server.\n\
             System: {system}\n\
             System type: {system_type} (one of transition, recurrence, matrix, graph, algebraic)\n\
             Polynomial degree bound: {max_degree}\n\n\
             Workflow:\n\
             1. Call discover_invariants with system_type and the parsed transitions / initial_state / matrix / edges / expression for the system above.\n\
             2. For each exact invariant returned, call experiment with experiment_type='bounded_exhaustive' over a small state range to check it holds on every reachable state (keep the seed and bounds).\n\
             3. Call attack_conjecture on the invariant as a claim to try to break it; if a counterexample appears, refine with refine_abstraction or raise max_degree.\n\
             4. Only when the invariant survives, call generate_intermediate_lemmas and then verify_lean with expected_statement exactly matching the invariant.\n\
             5. Store confirmed results with knowledge_store: CANDIDATE_KNOWLEDGE for computational evidence, VERIFIED_KNOWLEDGE only with the Lean artifact id, verification_status=VERIFIED and tier=VERIFIED_KNOWLEDGE.\n\n\
             Report the invariant, the evidence for it, and the verification tier it actually reached.",
            system = argument_value(values, "system_description"),
            system_type = argument_value(values, "system_type"),
            max_degree = argument_value(values, "max_degree"),
        ),
        "refute_or_repair_conjecture" => {
            let variables = argument_value(values, "variables");
            let variables_hint = if variables.is_empty() {
                "infer free variables from the conjecture".to_owned()
            } else {
                variables
            };
            format!(
                "You are testing a conjecture with the MathMind MCP server.\n\
                 Conjecture: {conjecture}\n\
                 Domain: {domain}\n\
                 Variables: {variables_hint}\n\n\
                 Workflow:\n\
                 1. Call attack_conjecture with the domain, variables, a modest search_bound and trials; it checks boundary cases, seeded random trials, bounded exhaustive search and symbolic differences.\n\
                 2. If a counterexample is returned, restate it precisely (values, why the claim fails) and try to minimize it by shrinking the witness.\n\
                 3. Repair the conjecture: add the missing hypothesis or restrict the domain, then call attack_conjecture again on the repaired statement.\n\
                 4. If no counterexample survives, call experiment to gather additional seeded evidence and generate_intermediate_lemmas if you want to attempt a proof.\n\
                 5. Persist the outcome with knowledge_store: verification_status=REFUTED for a disproved statement (with the counterexample in payload), CANDIDATE for a repaired-but-unproved statement.\n\n\
                 Final answer: the verdict (REFUTED / REPAIRED / INCONCLUSIVE), the witness or repair, and exactly which evidence supports it.",
                conjecture = argument_value(values, "conjecture"),
                domain = argument_value(values, "domain"),
            )
        }
        "formalize_and_verify_lean4" => format!(
            "You are formalizing and verifying a statement with the MathMind MCP server.\n\
             Informal statement: {statement}\n\
             Theorem name: {theorem_name}\n\n\
             Workflow:\n\
             1. Call generate_intermediate_lemmas for the target statement to get a topologically ordered proof plan with Lean skeletons.\n\
             2. Write a complete Lean 4 source declaring theorem {theorem_name}: imports first, no sorry/admit, no custom axioms, no unsafeCast / set_option debug.skipKernelTC / lcProof / #eval / #check / #print.\n\
             3. Call verify_lean with lean_source, theorem_name and expected_statement written exactly as the Lean type you intend (implicit arguments and coercions included, e.g. 'forall (n : Nat), n + 0 = n').\n\
             4. Inspect the artifact: verified, statement_matched, axioms, forbidden_constructs. Only verified=true with statement_matched=true, intended axioms only (propext, Classical.choice, Quot.sound) and no forbidden constructs counts as success. If it fails, fix the proof or the statement formulation and re-run.\n\
             5. On success, call knowledge_store with tier=VERIFIED_KNOWLEDGE, verification_status=VERIFIED and verification_artifact_id set to the artifact id; include lean_source in payload so the claim can be re-verified.\n\n\
             Never present an unverified draft as proved.",
            statement = argument_value(values, "statement"),
            theorem_name = argument_value(values, "theorem_name"),
        ),
        other => format!("Unknown MathMind prompt {other:?}."),
    }
}

/// Render one prompt, validating required arguments.
pub fn get_prompt(name: &str, arguments: &Map<String, Value>) -> Result<Value, RpcError> {
    let spec = prompt_specs()
        .into_iter()
        .find(|candidate| candidate.name == name)
        .ok_or_else(|| RpcError::invalid_params(format!("Unknown prompt {name:?}")))?;
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for argument in &spec.arguments {
        let supplied = match arguments.get(argument.name) {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                return Err(RpcError::invalid_params(format!(
                    "Prompt argument {:?} must be a string",
                    argument.name
                )));
            }
        };
        let value = supplied
            .or_else(|| argument.default.map(str::to_owned))
            .unwrap_or_default();
        if argument.required && value.trim().is_empty() {
            return Err(RpcError::invalid_params(format!(
                "Missing required prompt argument {:?}",
                argument.name
            )));
        }
        values.insert(argument.name.to_owned(), value);
    }
    Ok(json!({
        "description": spec.description,
        "messages": [{
            "role": "user",
            "content": {"type": "text", "text": render(spec.name, &values)},
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_prompts_are_listed_with_arguments() {
        let listed = prompt_list_json();
        let prompts = listed["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 4);
        assert!(prompts[0]["arguments"].as_array().unwrap().len() >= 2);
    }

    #[test]
    fn required_argument_is_enforced() {
        let error = get_prompt("investigate_problem", &Map::new()).unwrap_err();
        assert_eq!(error.code, crate::error::codes::INVALID_PARAMS);
    }

    #[test]
    fn defaults_are_rendered_into_the_message() {
        let arguments = Map::from_iter([(
            "problem".to_owned(),
            Value::String("x^2 - 1 = (x-1)(x+1)".to_owned()),
        )]);
        let prompt = get_prompt("investigate_problem", &arguments).unwrap();
        let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("x^2 - 1"));
        assert!(text.contains("Domain hint: auto"));
        assert!(text.contains("Search depth: 2"));
        assert_eq!(prompt["messages"][0]["role"], json!("user"));
    }

    #[test]
    fn unknown_prompt_is_invalid_params() {
        let error = get_prompt("nope", &Map::new()).unwrap_err();
        assert_eq!(error.code, crate::error::codes::INVALID_PARAMS);
    }

    #[test]
    fn every_prompt_renders_with_required_arguments() {
        for spec in prompt_specs() {
            let mut arguments = Map::new();
            for argument in &spec.arguments {
                if argument.required {
                    arguments.insert(argument.name.to_owned(), Value::String("sample".to_owned()));
                }
            }
            let rendered = get_prompt(spec.name, &arguments).unwrap();
            assert!(
                !rendered["messages"][0]["content"]["text"]
                    .as_str()
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
