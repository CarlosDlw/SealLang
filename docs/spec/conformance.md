# Specification conformance

This chapter turns the specification into an executable contract. A conforming
implementation accepts the positive fixtures, rejects the negative fixtures with
the specified stable code, and preserves the behavior of every example at both
`-O0` and `-O2`.

Conformance is layered. An implementation may claim a lower layer without the
higher ones; the shipped compiler claims all layers.

| Level | Claim |
|-------|-------|
| C1 — Lexical | Source text produces the tokens, literals, and lexical diagnostics in [`lexical.md`](lexical.md) |
| C2 — Grammar | Accepted files derive from [`grammar.md`](grammar.md), and invalid files are rejected or recovered only for tooling |
| C3 — Static | Names, types, ownership, initialization, borrowing, patterns, `unsafe`, constants, and FFI follow [`static-semantics.md`](static-semantics.md) |
| C4 — Dynamic | Evaluation, memory, layout, ABI, destruction, panics, and undefined behavior follow [`dynamic-semantics.md`](dynamic-semantics.md) |
| C5 — Editions | `deprecated(...)`, lint control, and package editions follow S56–S57 and the edition policy |

## Grammar audit

The concrete grammar was audited against the parser modules that implement it.
The mapping is deliberate: every production has one owner, and a change to a
production must change its owning parser module and its tests in the same
commit.

| Grammar area | Implementation | Primary tests |
|--------------|----------------|---------------|
| `file`, `module-decl`, `use-decl` | `crates/parser/src/parser.rs`, `module.rs` | `crates/parser/src/tests/{modules,imports}.rs` |
| Declaration prefix, attributes, and modifiers | `crates/parser/src/{attributes,modifiers,cfg}.rs` | `crates/parser/src/tests/{attributes,visibility,deprecated,cfg}.rs`; `crates/attributes/src/tests.rs` |
| Functions, constants, statics | `crates/parser/src/parser.rs` | `crates/parser/src/tests/{items,stmts,globals}.rs` |
| Structs, enums, variants, fields | `crates/parser/src/parser.rs`, `extern_item.rs` | `crates/parser/src/tests/{structs,enums,tuple_variants,extern_items}.rs` |
| Unions, union literals and patterns | `crates/parser/src/parser.rs`, `extern_item.rs` | `crates/parser/src/tests/unions.rs` |
| Type aliases | `crates/parser/src/parser.rs` | `crates/parser/src/tests/type_aliases.rs` |
| Traits, impls, methods | `crates/parser/src/parser.rs`, `generics.rs` | `crates/parser/src/tests/{traits,impls,methods,generics}.rs` |
| Associated types, equality bindings, qualified projections | `crates/parser/src/parser.rs`, `generics.rs`, `types.rs` | `crates/parser/src/tests/{traits,impls,generics,types}.rs` |
| External declarations | `crates/parser/src/extern_item.rs` | `crates/parser/src/tests/{extern_items,fn_sigs}.rs` |
| Generic parameters, arguments, bounds, `where` | `crates/parser/src/generics.rs` | `crates/parser/src/tests/{generics,arrays}.rs` |
| Types, references, raw pointers, `dyn`, function types | `crates/parser/src/types.rs` | `crates/parser/src/tests/{fn_ptrs,dyn_types,arrays,slices,tuples}.rs` |
| Expressions, precedence, calls, casts | `crates/parser/src/expr.rs` | `crates/parser/src/tests/{exprs,casts,closures,methods}.rs` |
| Blocks, statements, loops | `crates/parser/src/stmt.rs` | `crates/parser/src/tests/{stmts,for_loop,if_let,while_let}.rs` |
| Patterns and match arms | `crates/parser/src/pattern.rs` | `crates/parser/src/tests/{match_expr,match_advanced}.rs` |
| Lexical tokens, literals, trivia | `crates/lexer/src/*` | `crates/lexer/src/tests/{tokens,numbers,literals,trivia,recovery}.rs` |
| Macro definition, rules, calls, captures, repetitions, templates | `crates/parser/src/macros.rs` | `crates/parser/src/tests/macros.rs`; `crates/expand/src/tests/{matcher,template,repeat,ident,definitions}.rs` |

The grammar is an acceptance grammar, not a description of recovery. `E1001`
through `E1017` and the external/modifier codes are the normative rejection
codes; the parser's total tree and synchronization points are implementation
requirements for editors (G45). A recovered file is never a conforming program.

## Static evidence

| Area | Rules | Evidence |
|------|-------|----------|
| Modules, imports, re-exports, visibility | S1–S8, S13 | `crates/hir/src/tests/{modules,imports,reexports,prelude,api,packages}.rs`; `examples/multi-module`, `examples/workspace` |
| Variant imports, globs, constructors, patterns, prelude | G3, G39, S3–S5, S7–S9, S77 | `crates/parser/src/tests/{imports,match_expr}.rs`; `crates/hir/src/tests/{variant_imports,glob_imports,reexports,prelude}.rs`; `crates/typeck/src/tests/variant_imports.rs`; `crates/driver/tests/{variant_api,examples}.rs`; `examples/stdlib/tests/variant_imports.sl`; `examples/071_variant_constructors.sl`; `examples/072_glob_imports.sl` |
| Namespaces, scopes, definitions | S9–S12 | `crates/hir/src/tests/{resolve,modules,imports}.rs`; `crates/parser/src/tests/items.rs` |
| Declaration attributes and harness entry points | G51, S78 | `crates/parser/src/tests/attributes.rs`; `crates/attributes/src/tests.rs`; `crates/hir/src/tests/{attributes,cfg,deprecated}.rs`; `crates/typeck/src/tests/{deprecated,fn_ptrs}.rs`; `crates/codegen/tests/{harness,track_caller}.rs`; `crates/driver/tests/attributes.rs`; `crates/cli/tests/project_cli.rs::seal_test_discovers_an_attribute_test`; `examples/stdlib/tests/attributes.sl` |
| Types, generics, traits, object safety | S14–S27 | `crates/typeck/src/tests/{types,generics,traits,dyn_types,fn_traits,fn_ptrs,sized}.rs`; `crates/hir/src/tests/{traits,generics,dyn_types}.rs` |
| `Sized` bounds and per-instance pointer metadata | G16, S15, S17, S19, S21 | `crates/parser/src/tests/generics.rs::{sized_and_relaxed_sized_bounds_parse_in_every_order,malformed_sized_bounds_are_rejected,relaxed_sized_is_rejected_in_non_parameter_positions,duplicate_relaxed_sized_is_rejected_once}`; `crates/hir/src/tests/generics.rs::{sizedness_is_the_final_answer_after_inline_and_where_bounds,duplicate_relaxed_sized_across_inline_and_where_is_rejected,sized_trait_declarations_are_rejected_but_type_names_remain_legal}`; `crates/layout/src/layout.rs::{a_pointer_to_a_relaxed_parameter_has_dependent_layout,a_pointer_holding_relaxed_aggregate_has_thin_and_fat_layouts,opaque_and_c_signature_pointers_are_thin}`; `crates/typeck/src/tests/{sized,raw_casts,raw_methods,raw_deref,ffi}.rs`; `crates/ty/src/ffi.rs::a_dependent_pointer_is_not_ffi_safe`; `crates/mono/src/tests/sized.rs`; `crates/error-codes/src/lib.rs::sized_codes_explain_the_bound_contract` |
| Expressions, coercions, casts, calls | S28–S38 | `crates/typeck/src/tests/{operators,casts,calls,methods,fn_ptrs,fn_traits,closures,indexing_protocol}.rs` |
| Ownership, initialization, drops | S39–S41, S44 | `crates/borrowck/src/tests/{drops,drop_rules,copy_optin,constructors}.rs`; `crates/typeck/src/tests/{init,drop_builtin,forget_builtin}.rs`; `crates/hir/src/tests/{copy_impls,drop_impls,drop_builtin}.rs` |
| Borrowing and global effects | S42–S43 | `crates/borrowck/src/tests/{borrows,calls,arrays,closures}.rs`; `crates/driver/tests/global_diagnostics.rs` |
| Patterns, match, loops | S45–S48 | `crates/typeck/src/tests/{match_expr,match_advanced,slice_patterns,reference_patterns,for_loop,if_let,while_let}.rs` |
| Unsafe, raw pointers, C interop | S49–S52 | `crates/typeck/src/tests/{raw_pointers,raw_deref,raw_casts,raw_methods,ffi,c_types}.rs`; `crates/driver/tests/linking.rs`; `examples/` FFI examples |
| Raw views | S66 | `crates/hir/src/tests/raw_views.rs`; `crates/typeck/src/tests/raw_views.rs`; `crates/mir/src/tests/raw_views.rs`; `crates/mono/src/tests/raw_views.rs`; `crates/borrowck/src/tests/raw_view_matrix.rs`; `crates/driver/tests/raw_views.rs`; `examples/056_raw_view.sl` |
| Postfix propagation | S75 | `crates/parser/src/tests/exprs.rs::{postfix_question_parses_and_keeps_its_span,repeated_question_suffixes_nest}`; `crates/hir/src/tests/try_protocol.rs`; `crates/typeck/src/tests/try_expr.rs`; `crates/mir/src/tests/try_expr.rs`; `crates/borrowck/src/tests/try_expr.rs`; `crates/mono/src/tests/protocols.rs`; `crates/codegen/tests/try_operator.rs`; `examples/060_try_operator.sl` |
| Constants, statics, evaluation, constant methods | S53–S55, S74 | `crates/const-eval` tests; `crates/parser/src/tests/impls.rs`; `crates/hir/src/tests/{methods,traits,drop_impls}.rs`; `crates/typeck/src/tests/globals.rs`; `crates/driver/tests/{global_diagnostics,examples,explain}.rs`; `examples/039_const_static.sl`; `examples/059_const_methods.sl` |
| Const generics and type-level constant expressions | G15, G19, S21, S36 | `crates/parser/src/tests/arrays.rs`; `crates/typeck/src/tests/const_generics.rs`; `crates/const-query/tests/const_expr.rs`; `crates/codegen/tests/const_generics.rs`; `crates/driver/tests/{generic_diagnostics,examples}.rs`; `examples/084_const_generics.sl`; `examples/085_const_exprs.sl` |
| Deprecation, lints, editions | S56–S57 | `crates/parser/src/tests/deprecated.rs`; `crates/hir/src/tests/deprecated.rs`; `crates/typeck/src/tests/deprecated.rs`; `crates/driver/tests/diagnostics.rs`; `examples/deprecation` |
| Unions | S67–S73 | `crates/parser/src/tests/unions.rs`; `crates/hir/src/tests/unions.rs`; `crates/layout/tests/unions.rs`; `crates/typeck/src/tests/{unions,union_patterns}.rs`; `crates/borrowck/src/tests/unions.rs`; `crates/mir/src/tests/unions.rs`; `crates/mono/src/tests/unions.rs`; `crates/const-eval/tests/unions.rs`; `crates/codegen/tests/unions.rs`; `crates/driver/tests/{union_diagnostics,union_api}.rs`; `crates/cli/tests/union_surface.rs`; `examples/058_union.sl` |
| Type aliases | S61–S65 | `crates/parser/src/tests/type_aliases.rs`; `crates/hir/src/tests/type_aliases.rs` (including `an_alias_imported_from_a_dependency_expands_in_a_consumer`, `a_dependency_alias_can_be_re_exported_under_a_new_name`, `a_non_nominal_alias_cannot_name_a_constructor`, and `a_public_alias_to_a_private_target_is_rejected`); `crates/driver/tests/type_aliases.rs`; `crates/api/src/semver.rs` (`adding_a_type_alias_is_minor`, `changing_a_type_alias_target_is_breaking`, `removing_a_type_alias_is_breaking`); `crates/driver/tests/plan_file.rs::plan_mode_emits_type_aliases_in_the_api_snapshot`; `crates/doc/src/lib.rs::a_type_alias_keeps_its_kind_and_target_in_json_and_html`; `crates/cli/tests/acceptance.rs::the_type_alias_example_exposes_canonical_aliases`; `examples/type-aliases` |
| Default type parameters: declarations and bounds | G15, S21 | `crates/parser/src/tests/generics.rs::{defaults_parse_on_every_declaration_form_and_keep_the_parameter_span,defaults_accept_bounds_a_trailing_comma_and_nested_closers,malformed_defaults_recover_without_losing_the_declaration}`; `crates/hir/src/tests/generics.rs::{defaults_lower_for_every_allowed_owner_and_fill_trailing_arguments,a_default_on_another_declaration_form_reports_its_owner,a_default_must_be_trailing_and_may_only_use_earlier_parameters,a_default_expansion_cycle_reports_the_full_path,self_is_legal_in_a_trait_default_but_not_in_a_struct_default}`; `crates/hir/src/tests/api.rs::a_public_default_cannot_expose_a_private_type`; `crates/typeck/src/tests/generics.rs::{a_default_may_be_another_bounded_parameter,default_bounds_are_checked_at_the_parameter_declaration,a_self_dependent_default_needs_an_explicit_trait_object_argument}`; `crates/error-codes/src/lib.rs::default_type_parameter_codes_explain_the_contract`; `crates/driver/tests/explain.rs::default_type_parameter_codes_explain_the_action` |
| Default type parameters: use sites and instances | S21, S63 | `crates/hir/src/tests/generics.rs::{type_position_uses_fill_defaults_and_keep_the_arity_errors,expression_turbofish_fills_defaults_and_a_bare_path_stays_inferred,defaults_expand_in_bounds_supertraits_impl_headers_and_objects}`; `crates/hir/src/tests/type_aliases.rs::alias_defaults_expand_and_compose_with_a_nominal_alias`; `crates/typeck/src/tests/generics.rs::{type_position_defaults_and_a_trait_self_default_type_check,a_partial_turbofish_matches_the_fully_written_type_and_instance,defaulted_constructor_forms_type_check_and_infer_their_fields}`; `crates/typeck/src/tests/traits.rs::a_self_default_resolves_through_a_bound_and_an_impl_header`; `crates/mono/src/tests/defaults.rs::partial_full_and_inferred_turbofish_reuse_one_instance`; `crates/layout/src/layout.rs::a_defaulted_declaration_keeps_the_complete_instance_layout`; `crates/codegen/tests/defaults.rs::default_type_arguments_run_identically_at_both_optimization_levels` |
| Associated types, projections, bindings, and objects | G52–G56, S21–S23, S79–S86 | `crates/parser/src/tests/{traits,impls,generics,types}.rs`; `crates/hir/src/tests/{traits,dyn_types,generics,cfg,api,builtin_assoc_types}.rs`; `crates/typeck/src/tests/{traits,dyn_types,custom_dst,copy_optin}.rs`; `crates/borrowck/src/tests/generics.rs`; `crates/layout/src/layout.rs`; `crates/mono/src/tests/{vtables,validate}.rs`; `crates/codegen/tests/associated_types.rs`; `crates/driver/tests/{plan_file,examples,spec_docs}.rs`; `crates/api/src/{snapshot,semver}.rs`; `crates/doc/src/lib.rs`; `crates/cli/tests/acceptance.rs`; `examples/stdlib/tests/associated_types.sl`; `examples/073_associated_types.sl` |
| Default type parameters: API and docs | S21, S63 | `crates/driver/tests/plan_file.rs::plan_mode_emits_default_type_parameters_in_the_api_snapshot`; `crates/api/src/snapshot.rs::{generic_parameters_round_trip_in_declaration_order,version_one_is_rejected_with_regeneration_guidance}`; `crates/api/src/semver.rs::{adding_a_default_is_minor_and_changing_or_removing_it_is_breaking,adding_removing_or_renaming_a_parameter_is_breaking}`; `crates/cli/src/tests/semver.rs::a_changed_default_is_breaking_and_an_added_default_is_minor`; `crates/cli/tests/workspace_cli.rs::semver_check_rejects_a_changed_default_and_accepts_an_added_one`; `crates/doc/src/lib.rs::generic_parameters_reach_json_and_html_for_struct_trait_and_alias`; `crates/driver/tests/examples.rs::default_type_parameters_example_runs_at_both_optimization_levels`; [`examples/067_default_type_parameters.sl`](../../examples/067_default_type_parameters.sl) |
| Deref protocols, autoderef, and coercions | S87–S90 | `crates/hir/src/tests/{protocols,builtin_assoc_types}.rs`; `crates/typeck/src/tests/deref.rs`; `crates/mir/src/tests/deref.rs`; `crates/borrowck/src/tests/deref.rs`; `crates/codegen/tests/deref.rs`; `crates/driver/tests/{examples,spec_docs,protocol_diagnostics}.rs`; `crates/cli/tests/acceptance.rs`; `examples/stdlib/tests/deref.sl`; [`examples/074_deref.sl`](../../examples/074_deref.sl) |
| Owning unsizing | S91–S93 | `crates/hir/src/tests/coerce_unsized.rs`; `crates/ty/src/unsize/tests.rs`; `crates/typeck/src/tests/{coerce_unsized,coerce_unsized_dyn,coerce_unsized_nested}.rs`; `crates/mir/src/tests/{coerce_unsized,coerce_unsized_dyn}.rs`; `crates/borrowck/src/tests/coerce_unsized_dyn.rs`; `crates/mono/src/tests/coerce_unsized_dyn.rs`; `crates/const-eval/tests/errors.rs::owning_unsizing_is_rejected_in_a_constant_initializer`, `::owning_unsizing_is_rejected_inside_a_const_function`; `crates/codegen/tests/{coerce_unsized,coerce_unsized_nested}.rs`; `crates/driver/tests/{examples,spec_docs,plan_file,explain}.rs`; `crates/cli/tests/acceptance.rs::the_owning_unsizing_example_builds_and_runs_in_a_project`; [`examples/075_owning_unsizing.sl`](../../examples/075_owning_unsizing.sl) |
| Declarative macros: namespace, validation, boundaries, templates, hygiene, generated units, limits, API | L23, G57–G61, S95–S104 | `crates/lexer/src/tests/tokens.rs`; `crates/parser/src/tests/macros.rs`; `crates/expand/src/tests/*`; `crates/hir/src/tests/{macros,item_macros,generated_macros,lints}.rs`; `crates/hir/src/tests/protocols.rs`; `crates/driver/tests/{macros,macro_items,macro_api,expand_cli,editors,robustness,perf,spec_docs}.rs`; `crates/cli/tests/{expand_cli,acceptance}.rs`; `examples/stdlib/tests/macros.sl`; [`examples/078_macros.sl`](../../examples/078_macros.sl)–[`081_macro_identifiers.sl`](../../examples/081_macro_identifiers.sl); [`docs/language/macros.md`](../language/macros.md) |
| Associated constants: declarations, definitions, selection, and objects | G62–G65, S105–S112 | `crates/parser/src/tests/{traits,impls,exprs}.rs`; `crates/hir/src/tests/{associated_consts,traits,attributes,cfg,api}.rs`; `crates/typeck/src/tests/associated_consts.rs`; `crates/mono/src/tests/associated_consts.rs`; `crates/const-eval/tests/instances.rs`; `crates/codegen/tests/associated_consts.rs`; `crates/driver/tests/{associated_consts,explain,examples}.rs`; `crates/api/src/{snapshot,semver}.rs`; `crates/doc/src/{lib,html}.rs`; `crates/ide/src/host.rs`; `crates/lsp/tests/stdio.rs`; `crates/cli/tests/{acceptance,diagnostics_oracle}.rs`; [`examples/082_associated_consts.sl`](../../examples/082_associated_consts.sl) |
| Entry-return contract | S94 | `crates/hir/src/tests/protocols.rs::entry_return_implementations_are_shape_checked`; `crates/hir/src/tests/try_protocol.rs`; `crates/typeck/src/tests/entry_return.rs::{unit_and_i32_entries_take_the_compiler_fast_path,a_local_implementation_resolves_to_its_concrete_method,a_type_without_an_implementation_is_rejected_at_the_definition,a_primitive_without_a_conversion_names_the_accepted_forms,an_overlapping_implementation_is_reported_as_ambiguous,a_self_dependent_implementation_is_reported_as_recursive}`; `crates/driver/tests/{entry_return,entry_return_selected,explain}.rs`; `crates/codegen/tests/harness.rs::{a_harness_entry_ignores_the_process_entry_contract,an_entry_return_implementation_does_not_relax_the_test_signature}`; `crates/cli/tests/project_cli.rs::{a_selected_entry_returning_result_decides_the_status,a_freestanding_entry_returning_result_converts_before_exit}`; `crates/driver/tests/examples.rs::entry_return_example_checks_and_runs_at_both_optimization_levels`; `crates/driver/tests/spec_docs.rs`; [`examples/077_entry_return.sl`](../../examples/077_entry_return.sl); [`docs/language/entry-return.md`](../language/entry-return.md) |

## Dynamic evidence

| Area | Rules | Evidence |
|------|-------|----------|
| Postfix propagation | D36 | `crates/mir/src/tests/try_expr.rs`; `crates/borrowck/src/tests/try_expr.rs`; `crates/codegen/tests/try_operator.rs`; `crates/driver/tests/examples.rs::try_operator_example_runs_at_both_optimization_levels`; [`examples/060_try_operator.sl`](../../examples/060_try_operator.sl) |
| Variant imports, globs, and re-exports | D37 | `crates/codegen/tests/acceptance/codegen.rs::{imported_variant_constructors_produce_the_qualified_values,glob_imported_variant_constructors_produce_the_qualified_values,imported_variant_patterns_match_the_qualified_values}`; `crates/driver/tests/examples.rs::variant_examples_check_and_run_at_both_optimization_levels`; [`examples/071_variant_constructors.sl`](../../examples/071_variant_constructors.sl); [`examples/072_glob_imports.sl`](../../examples/072_glob_imports.sl) |
| Evaluation order, short-circuiting, calls | D1–D9 | `crates/typeck/src/tests/{operators,calls,methods,closures}.rs`; `crates/driver/tests/examples.rs`; `examples/` numbered programs |
| Integer and float semantics | D9–D12 | `crates/typeck/src/tests/{operators,casts}.rs`; `crates/codegen/tests/end_to_end.rs`; `examples/035_numeric_casts.sl` |
| Equality and layout | D11, D19 | `crates/ty/src` and `crates/layout/src` tests; `crates/codegen/tests/end_to_end.rs`; `docs/types.md` layout fixtures |
| References, raw pointers, UB contracts | D13–D16 | `crates/borrowck/src/tests/borrows.rs`; `crates/typeck/src/tests/raw_*.rs`; `crates/const-eval` raw tests |
| Raw views | D31 | `crates/codegen/tests/end_to_end.rs::{a_thin_raw_view_reads_and_writes,a_fat_raw_view_reads_a_string_a_slice_and_a_trait_object,a_dependent_raw_view_uses_the_concrete_shape,raw_view_empty_strings_slices_and_zsts_are_copied,a_raw_view_evaluates_its_source_once}`; `crates/driver/tests/raw_views.rs`; `crates/driver/tests/examples.rs::raw_view_example_runs_at_both_optimization_levels`; [`examples/056_raw_view.sl`](../../examples/056_raw_view.sl) |
| `?Sized` erasure and per-instance pointer shape | D19 | `crates/codegen/src/tests/generics.rs::{relaxed_pointer_instances_use_the_concrete_abi,relaxed_pointer_instances_get_the_concrete_debug_shape}`; `crates/cli/tests/project_cli.rs::relaxed_sized_pointer_operations_run_in_one_program`; `crates/driver/tests/examples.rs::sized_bound_example_checks_and_runs_at_both_optimization_levels`; [`examples/055_sized_bound.sl`](../../examples/055_sized_bound.sl) |
| Drop order and overwrite | D17–D18 | `crates/borrowck/src/tests/{drops,drop_rules}.rs`; `crates/codegen/tests/end_to_end.rs` |
| ABI, C interop, entry point, exit | D19–D22 | `crates/codegen/tests/end_to_end.rs`; `crates/codegen/tests/{entry_return,harness}.rs`; `crates/driver/tests/{entry_return,entry_return_selected}.rs`; `crates/driver/tests/{linking,runtime_archive}.rs`; `crates/cli/tests/project_cli.rs::{a_kernel_template_builds_freestanding_and_exits_42,a_freestanding_entry_returning_result_converts_before_exit}`; `examples/freestanding` |
| Constants and statics at run time | D23–D24 | `crates/const-eval` tests; `crates/driver/tests/global_diagnostics.rs`; `crates/driver/tests/examples.rs::const_method_example_runs_at_both_optimization_levels`; [`examples/059_const_methods.sl`](../../examples/059_const_methods.sl) |
| Determinism and optimization agreement | D25, D28–D30 | `crates/driver/tests/examples.rs`; `crates/cli/tests/project_cli.rs::verify_repro_builds_two_copies_and_finds_them_identical`; `examples/README.md` |
| Unions | D32–D35 | `crates/layout/tests/unions.rs`; `crates/codegen/tests/unions.rs` (offset zero, overwrite, move-out, destructor once, whole-union assignment, static image, layout, zero-sized); `crates/const-eval/tests/unions.rs`; `crates/driver/tests/examples.rs::union_example_runs_at_both_optimization_levels`; [`examples/058_union.sl`](../../examples/058_union.sl) |
| Associated-type erasure | D38 | `crates/mir/src/tests`; `crates/mono/src/tests/{vtables,validate}.rs`; `crates/layout/src/layout.rs`; `crates/codegen/tests/associated_types.rs`; `crates/driver/tests/examples.rs::associated_type_example_checks_and_runs_at_both_optimization_levels`; [`examples/073_associated_types.sl`](../../examples/073_associated_types.sl) |
| Type alias erasure | D30 | `crates/driver/tests/type_aliases.rs::aliases_check_through_typeck_borrowck_and_monomorphization`; `examples/type-aliases` |
| Deref calls, loans, and erasure | D39 | `crates/mir/src/tests/deref.rs`; `crates/borrowck/src/tests/deref.rs`; `crates/codegen/tests/deref.rs`; `crates/driver/tests/examples.rs::deref_example_checks_and_runs_at_both_optimization_levels`; `crates/driver/tests/spec_docs.rs`; [`examples/074_deref.sl`](../../examples/074_deref.sl) |
| Owning-unsizing rebuild | D40 | `crates/mir/src/tests/{coerce_unsized,coerce_unsized_dyn}.rs`; `crates/mono/src/tests/coerce_unsized_dyn.rs`; `crates/codegen/tests/{coerce_unsized,coerce_unsized_nested}.rs`; `crates/driver/tests/examples.rs::owning_unsizing_example_checks_and_runs_at_both_optimization_levels`; `crates/driver/tests/spec_docs.rs`; [`examples/075_owning_unsizing.sl`](../../examples/075_owning_unsizing.sl) |
| Macro expansion produces ordinary code | D42 | `crates/driver/tests/examples.rs::{macro_expression_example_checks_and_runs_at_both_optimization_levels,macro_item_example_checks_and_runs_at_both_optimization_levels,macro_hygiene_example_checks_and_runs_at_both_optimization_levels,macro_identifiers_example_checks_and_runs_at_both_optimization_levels}`; `crates/hir/src/tests/generated_macros.rs`; `crates/codegen/tests/end_to_end.rs`; [`examples/078_macros.sl`](../../examples/078_macros.sl)–[`081_macro_identifiers.sl`](../../examples/081_macro_identifiers.sl) |
| Associated-constant values | D43–D44 | `crates/const-eval/tests/instances.rs`; `crates/mono/src/tests/associated_consts.rs`; `crates/codegen/tests/associated_consts.rs`; `crates/driver/tests/associated_consts.rs`; `crates/driver/tests/examples.rs::associated_const_example_checks_and_runs_at_both_optimization_levels`; [`examples/082_associated_consts.sl`](../../examples/082_associated_consts.sl) |
| Entry conversion call | D41 | `crates/mono/src/tests/roots.rs`; `crates/codegen/src/tests/entry.rs`; `crates/codegen/tests/entry_return.rs::{the_scalar_fast_paths_keep_their_status,a_custom_type_returns_its_chosen_status,the_conversion_runs_exactly_once,the_conversion_drops_its_parameter_exactly_once,a_fallible_enum_maps_ok_to_zero_and_err_to_one,the_legacy_path_never_treats_an_aggregate_as_zero}`; `crates/driver/tests/entry_return.rs::{ok_and_err_use_the_core_status,a_payload_destructor_runs_before_the_process_exits,a_tracked_entry_reports_the_process_entry}`; `examples/stdlib/tests/result.sl`; [`examples/077_entry_return.sl`](../../examples/077_entry_return.sl) |

## Commands

Run the focused suites while changing a chapter:

```console
$ cargo test -p seal-lexer -p seal-parser
$ cargo test -p seal-hir -p seal-typeck
$ cargo test -p seal-borrowck -p seal-const-eval
$ cargo test -p seal-driver -p seal-codegen
```

Run the complete gate before declaring conformance:

```console
$ cargo fmt --all -- --check
$ cargo clippy --workspace --all-targets --locked -- -D warnings
$ cargo build --workspace --locked
$ RUST_MIN_STACK=8388608 cargo test --workspace --locked
$ RUST_MIN_STACK=8388608 cargo test --workspace --locked -j 1 -- --test-threads=1
$ target/debug/seal stdlib verify
$ target/debug/seal --project examples/multi-module verify-repro
```

The larger `RUST_MIN_STACK` is required by the deep-nesting parser test on a
2 MB test-thread stack; it is an environment setting, not a language rule. The
serial suite is the final gate because it also covers order-dependent state.

## Negative and boundary coverage

The conformance claim is not only the happy path. The following must stay green:

- lexical malformed input: unterminated strings/comments, invalid escapes,
  numeric separators, suffixes, BOM, bare CR, bidi characters, and control
  characters (`crates/lexer/src/tests/{recovery,literals,numbers,trivia}.rs`);
- grammar boundaries: empty generic lists, missing delimiters, mixed variant
  fields, module/import position, invalid modifiers, malformed `cfg`, malformed
  attributes, and recovery
  (`crates/parser/src/tests/{errors,recovery,attributes,visibility,cfg,imports}.rs`);
- static failures: wrong namespaces, private access, missing trait methods,
  overlapping impls, non-exhaustive matches, moved values, uninitialized reads,
  aliasing conflicts, unsupported casts, non-`Sized` storage, metadata-dependent
  pointer operations, invalid FFI, alias cycles/arity/namespace/bounds failures,
  associated-type declaration/definition/binding/object/projection failures,
  union field/active-field/pattern/FFI failures, and deref failures: reserved
  names, target shape and bindings, missing `DerefMut`, non-`Copy` moves,
  cycles and the step limit, raw-pointer/pattern/index non-autoderef, constant
  protocol steps, coercion kind or target mismatches, invalid `CoerceUnsized`
  implementation shapes, owning-path cycles and depth failures, missing or
  mismatched owning terminals, and constant owning unsizing
  (`crates/typeck/src/tests`, `crates/borrowck/src/tests`,
  `crates/driver/tests/*_diagnostics.rs`, `crates/hir/src/tests/type_aliases.rs`,
  `crates/hir/src/tests/protocols.rs`, `crates/typeck/src/tests/deref.rs`,
  `crates/driver/tests/union_diagnostics.rs`);
- entry failures: a parameterized, generic, missing, or duplicated entry point;
  a return type without an implementation (local and foreign); `!`, a `dyn`
  object, and a pointer to one; an alias whose projection does not resolve; a
  redeclared `EntryReturn`; a tracked conversion method; and `Result`
  without `core` as an ordinary unresolved type rather than `E6001`
  (`crates/hir/src/tests/protocols.rs`, `crates/typeck/src/tests/entry_return.rs`,
  `crates/driver/tests/{entry_return,entry_return_selected,explain}.rs`,
  `crates/codegen/tests/harness.rs`);
- dynamic boundaries: panic status 101, freestanding trap, bounds checks,
  division by zero, drop order, `mem::forget`, and `-O0`/`-O2` agreement
  (`crates/driver/tests/examples.rs`, `examples/`).

## Changing the specification

A change to the language contract MUST update, in one change:

1. the owning rule in this directory;
2. the parser, checker, or runtime implementation it describes;
3. the positive and negative tests that prove it;
4. the English guide and reference table when behavior is user-visible;
5. the RFC or edition entry when the change is not backward-compatible.

A rule identifier is never reused. A correction that changes meaning gets a new
rule or an explicit edition note. A test is evidence only when it fails for the
old behavior and passes for the new one; a compile-only check does not prove a
dynamic rule.

## Explicit non-goals

This specification does not define a mechanized proof (Coq, Lean, K), a
regulatory certification, a stable external ABI for Seal function pointers and
vtables, or the project/build/registry layer. Those are separate contracts.
Mechanized verification would be an additional assurance layer, not a
replacement for the executable conformance suite above.
