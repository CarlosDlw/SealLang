//! Building borrow-check diagnostics.

use seal_def::DefId;
use seal_diagnostics::{DiagCtxt, ErrorBuilder};
use seal_error_codes as codes;
use seal_hir::Hir;
use seal_mir::{Body, LocalKind, Place, Projection};
use seal_span::Span;
use seal_symbol::Interner;
use seal_ty::RefKind;

use crate::effects::{GlobalPath, GlobalStep};
use crate::loan::Loan;

/// Emits `E5xxx` diagnostics for one body.
pub(crate) struct Reporter<'a> {
    hir: &'a Hir,
    dcx: &'a DiagCtxt,
    body: &'a Body,
    interner: &'a Interner,
}

/// Adds a label at the borrow's last active use and explains the loan's extent.
///
/// The label answers where the loan stops being live; the note answers why the
/// conflict exists at all, and for a view names the operation that created a
/// checked loan from a pointer.
fn add_last_use<'a>(builder: ErrorBuilder<'a>, loan: &Loan, at: Span) -> ErrorBuilder<'a> {
    let description = loan.cause.description();
    let builder = match loan.last_use.filter(|last_use| *last_use != at) {
        Some(last_use) => builder.secondary(
            last_use,
            format!("the {description} is live until this use"),
        ),
        None => builder,
    };
    if loan.cause.is_view() {
        builder.note(format!(
            "a {description} creates a checked loan over the source place; the pointer value itself does not keep the source borrowed"
        ))
    } else {
        builder.note(
            "a borrow is live from its creation through its last use, not to the end of the enclosing scope",
        )
    }
}

impl<'a> Reporter<'a> {
    pub(crate) fn new(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        body: &'a Body,
        interner: &'a Interner,
    ) -> Self {
        Self {
            hir,
            dcx,
            body,
            interner,
        }
    }

    /// Returns the interner the diagnostics resolve names with.
    pub(crate) fn interner(&self) -> &'a Interner {
        self.interner
    }

    /// A write conflicts with a live shared loan of the same place.
    pub(crate) fn assign_while_borrowed(&self, place: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        let builder = self
            .dcx
            .error(format!(
                "cannot assign to `{name}` because {}",
                self.shared_borrow_phrase(loan)
            ))
            .code(codes::E5001.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        let builder = add_last_use(builder, loan, span).help(format!(
            "move this assignment after the {}'s last use, or end it first",
            loan.cause.description()
        ));
        // A view that reaches the owner through a call is the common case a
        // reader cannot fix by moving one line: the callee promised more than
        // the caller needed. Naming the annotation is the actionable answer.
        let builder = if loan.cause.is_view() {
            builder.help(
                "a view continues the loan of the place it was reached through; if the called \
                 function should return a view of one argument, write its region, as in \
                 `func f<'a>(value: *'a T) -> *'a T`, so the result names only that loan",
            )
        } else {
            builder
        };
        builder.emit();
    }

    /// A move conflicts with a live shared loan of the same place.
    pub(crate) fn move_while_borrowed(&self, place: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        let builder = self
            .dcx
            .error(format!(
                "cannot move out of `{name}` because {}",
                self.shared_borrow_phrase(loan)
            ))
            .code(codes::E5002.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .help(format!(
                "move this move after the {}'s last use, or end it first",
                loan.cause.description()
            ))
            .emit();
    }

    /// A read conflicts with a live exclusive loan of the same place.
    pub(crate) fn read_while_exclusively_borrowed(&self, place: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        let builder = self
            .dcx
            .error(format!(
                "cannot read `{name}` because {}",
                self.exclusive_borrow_phrase(&name, loan)
            ))
            .code(codes::E5007.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .help(format!(
                "read the place after the {}'s last use, or read through the reference",
                loan.cause.description()
            ))
            .emit();
    }

    /// A write conflicts with a live exclusive loan of the same place.
    pub(crate) fn write_while_exclusively_borrowed(&self, place: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        let builder = self
            .dcx
            .error(format!(
                "cannot assign to `{name}` because {}",
                self.exclusive_borrow_phrase(&name, loan)
            ))
            .code(codes::E5008.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .help(format!(
                "write after the {}'s last use, or end it first",
                loan.cause.description()
            ))
            .emit();
    }

    /// A move conflicts with a live exclusive loan of the same place.
    pub(crate) fn move_while_exclusively_borrowed(&self, place: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        let builder = self
            .dcx
            .error(format!(
                "cannot move out of `{name}` because {}",
                self.exclusive_borrow_phrase(&name, loan)
            ))
            .code(codes::E5008.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .help(format!(
                "move the value after the {}'s last use, or end it first",
                loan.cause.description()
            ))
            .emit();
    }

    /// A new borrow conflicts with a live loan of the same place.
    ///
    /// Shared loans coexist; every other combination is `E5008`. Two shared
    /// loans never reach this method, because the caller only calls it when one
    /// side is exclusive.
    pub(crate) fn borrow_conflict(&self, place: &Place, kind: RefKind, span: Span, loan: &Loan) {
        let name = self.place_text(place);
        if loan.cause.is_raw_view() {
            let builder = self
                .dcx
                .error(format!(
                    "cannot borrow `{name}` because {}",
                    self.view_phrase(loan)
                ))
                .code(codes::E5008.diag_code())
                .primary(span, "")
                .secondary(loan.span, self.loan_origin_label(loan));
            add_last_use(builder, loan, span)
                .help("end the conflicting view before creating this borrow")
                .emit();
            return;
        }
        let message = if kind.is_exclusive() {
            format!("cannot borrow `{name}` as mutable because it is already borrowed")
        } else {
            format!("cannot borrow `{name}` as shared because it is already borrowed as mutable")
        };
        let builder = self
            .dcx
            .error(message)
            .code(codes::E5008.diag_code())
            .primary(span, "")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .help(format!(
                "end the conflicting {} before creating this one",
                loan.cause.description()
            ))
            .emit();
    }

    /// An exclusive argument conflicts with a live loan of its pointee.
    pub(crate) fn exclusive_argument_borrowed(&self, argument: &Place, span: Span, loan: &Loan) {
        let name = self.place_text(argument);
        let builder = self
            .dcx
            .error(format!(
                "cannot pass `{name}` as an exclusive argument because it is borrowed"
            ))
            .code(codes::E5009.diag_code())
            .primary(span, "exclusive argument")
            .secondary(loan.span, self.loan_origin_label(loan));
        add_last_use(builder, loan, span)
            .note("an exclusive argument gives the callee sole access for the whole call")
            .help(format!(
                "move the call after the {}'s last use, or end it first",
                loan.cause.description()
            ))
            .emit();
    }

    /// An exclusive argument may name the same storage as another argument.
    ///
    /// Positions are counted from one and include every argument, so they match
    /// what the user sees at the call. Two copies of one pointer render the
    /// same place twice, which reads better as "both name `p`" than as
    /// "`p` and `p` may name the same storage".
    pub(crate) fn arguments_alias(
        &self,
        span: Span,
        first: (&Place, Span, usize),
        second: (&Place, Span, usize),
    ) {
        let first_name = self.place_text(first.0);
        let second_name = self.place_text(second.0);
        let message = if first_name == second_name {
            format!(
                "arguments {} and {} both name `{first_name}`",
                first.2 + 1,
                second.2 + 1
            )
        } else {
            format!(
                "arguments {} (`{first_name}`) and {} (`{second_name}`) may name the same storage",
                first.2 + 1,
                second.2 + 1
            )
        };
        self.dcx
            .error(message)
            .code(codes::E5010.diag_code())
            .primary(span, "")
            .secondary(first.1, format!("argument {}", first.2 + 1))
            .secondary(second.1, format!("argument {}", second.2 + 1))
            .note("the callee may access the pointee through both arguments, and one is exclusive")
            .help("pass references to distinct places")
            .emit();
    }

    /// A move takes a field out of a value whose type implements `Drop`.
    pub(crate) fn move_out_of_drop_type(&self, ty: seal_ty::TyId, span: Span) {
        let ty = self
            .hir
            .ty_ctxt()
            .display_with(ty, self.interner)
            .to_string();
        self.dcx
            .error(format!(
                "cannot move out of `{ty}`, which implements `Drop`"
            ))
            .code(codes::E5014.diag_code())
            .primary(span, "")
            .help("borrow the field (`&value`), move the whole value, or drop it")
            .emit();
    }

    /// A move takes one element out of an array.
    pub(crate) fn move_out_of_array(&self, place: &Place, span: Span) {
        let name = self.place_text(place);
        self.dcx
            .error("cannot move an element out of an array")
            .code(codes::E5015.diag_code())
            .primary(span, format!("`{name}` would be moved out"))
            .help("borrow the element (`&values[i]`) or iterate by reference")
            .emit();
    }

    /// An assignment initializes one field of a value that needs `Drop`.
    pub(crate) fn initialize_field_of_drop_type(&self, place: &Place, span: Span) {
        let name = self.place_text(place);
        self.dcx
            .error("cannot initialize one field of a value that needs `Drop`")
            .code(codes::E5016.diag_code())
            .primary(span, format!("`{name}` is assigned here"))
            .help("build the whole value in one expression")
            .emit();
    }

    /// A read reaches a place before every path initializes it.
    pub(crate) fn use_of_uninitialized(&self, place: &Place, span: Span) {
        let name = self.place_text(place);
        self.dcx
            .error(format!("`{name}` is possibly uninitialized here"))
            .code(codes::E5003.diag_code())
            .primary(span, "")
            .help("assign a value on every path before reading it")
            .emit();
    }

    /// A reference to storage owned by the callee escapes.
    pub(crate) fn return_local_reference(&self, loan: &Loan, span: Span) {
        let name = self.place_text(&loan.place);
        self.dcx
            .error(format!(
                "cannot return a reference to `{name}`, which is a local of this function"
            ))
            .code(codes::E5004.diag_code())
            .primary(span, "returned here")
            .secondary(loan.span, "borrow created here")
            .help("return a reference to a parameter, or to data the caller owns")
            .emit();
    }

    /// The returned value borrows from a region the result does not name.
    pub(crate) fn return_region_mismatch(
        &self,
        region: seal_ty::RegionKind,
        named: &[seal_ty::RegionParamId],
        span: Span,
        signature_span: Span,
    ) {
        let carried = crate::regions::region_text(self.interner, region);
        let promises = named
            .iter()
            .map(|id| format!("'{}`", self.interner.resolve(id.name)))
            .collect::<Vec<_>>()
            .join("` or `");
        let promised = if named.len() == 1 {
            format!("`{promises}")
        } else {
            format!("one of `{promises}")
        };
        if region.is_inferred() || region.is_erased() {
            self.dcx
                .error(format!(
                    "the returned value borrows from `{carried}`, which the result type does not name"
                ))
                .code(codes::E5017.diag_code())
                .primary(span, "returned here")
                .secondary(
                    signature_span,
                    format!("the result type promises {promised}"),
                )
                .help("return a value from a named region, or name the region it borrows from")
                .emit();
            return;
        }
        self.dcx
            .error(format!(
                "the returned value borrows from `{carried}`, but the result promises {promised}"
            ))
            .code(codes::E5018.diag_code())
            .primary(span, "returned here")
            .secondary(
                signature_span,
                format!("the result type promises {promised}"),
            )
            .help(format!(
                "declare the returned region as `{carried}`, or make `{carried}` outlive the promised region"
            ))
            .emit();
    }

    /// A field is initialized with a value from a region the aggregate does not
    /// name.
    ///
    /// `verb` spells the operation that writes the field, so construction and
    /// assignment read differently in the same diagnostic, and `named` tells
    /// whether the promise is a region parameter the writer could retarget.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn field_region_mismatch(
        &self,
        field: &str,
        region: seal_ty::RegionKind,
        promised: &str,
        named: bool,
        verb: &str,
        span: Span,
        aggregate_span: Span,
    ) {
        let carried = crate::regions::region_text(self.interner, region);
        let message = if region.is_inferred() || region.is_erased() {
            format!("the field `{field}` holds a borrow the aggregate does not name")
        } else {
            format!(
                "the field `{field}` holds a value from `{carried}`, which the aggregate does not \
                 name"
            )
        };
        self.dcx
            .error(message)
            .code(codes::E5020.diag_code())
            .primary(span, verb)
            .secondary(aggregate_span, format!("this value promises {promised}"))
            .help(if named {
                format!(
                    "write a value from {promised}, or name the borrowed region in the aggregate's \
                     region list"
                )
            } else {
                format!("write a value from {promised}, such as a literal or a constant")
            })
            .emit();
    }

    /// A call does not satisfy one of the callee's outlives bounds.
    pub(crate) fn call_outlives_violation(
        &self,
        longer: seal_ty::RegionParamId,
        shorter: seal_ty::RegionParamId,
        span: Span,
        signature_span: Span,
    ) {
        let longer = self.interner.resolve(longer.name);
        let shorter = self.interner.resolve(shorter.name);
        self.dcx
            .error(format!(
                "this call does not satisfy `'{longer}: '{shorter}`: the argument only borrows for `'{longer}`"
            ))
            .code(codes::E5019.diag_code())
            .primary(span, "the call is here")
            .secondary(
                signature_span,
                format!("the callee requires `'{longer}: '{shorter}`"),
            )
            .help("pass an argument whose region also borrows for the shorter region")
            .emit();
    }

    /// The result promises program lifetime, but the value borrows for a frame.
    pub(crate) fn return_static_shorter(
        &self,
        region: seal_ty::RegionKind,
        span: Span,
        signature_span: Span,
    ) {
        let carried = crate::regions::region_text(self.interner, region);
        self.dcx
            .error(format!(
                "the result promises `'static`, but the returned value borrows from `{carried}`"
            ))
            .code(codes::E5021.diag_code())
            .primary(span, "returned here")
            .secondary(signature_span, "the result type promises `'static`")
            .help("return program-lifetime storage such as a string literal, or name the shorter region")
            .emit();
    }

    /// A reference to frame storage is stored into memory that outlives the
    /// frame.
    pub(crate) fn store_local_reference(&self, loan: &Loan, span: Span) {
        let name = self.place_text(&loan.place);
        self.dcx
            .error(format!(
                "cannot store a reference to `{name}`, which is a local of this function, in storage that outlives it"
            ))
            .code(codes::E5004.diag_code())
            .primary(span, "stored here")
            .secondary(loan.span, "borrow created here")
            .help("borrow data the caller owns, or return the reference instead")
            .emit();
    }

    /// A call may read or write a mutable static the caller borrowed.
    pub(crate) fn call_global_conflict(
        &self,
        callee: seal_def::DefId,
        path: &GlobalPath,
        write: bool,
        span: Span,
        loan: &Loan,
    ) {
        let callee = self.interner.resolve(self.hir.definitions().name(callee));
        let path = self.global_path_text(path);
        let (code, message) = if write {
            (
                codes::E5013,
                format!(
                    "call to `{callee}` may write the mutable static `{path}` while it is borrowed"
                ),
            )
        } else {
            (
                codes::E5011,
                format!(
                    "call to `{callee}` may read the mutable static `{path}` while it is exclusively borrowed"
                ),
            )
        };
        let builder = self
            .dcx
            .error(message)
            .code(code.diag_code())
            .primary(span, "this call")
            .secondary(loan.span, self.loan_origin_label(loan))
            .note("the callee accesses the static directly or through another call");
        add_last_use(builder, loan, span).emit();
    }

    fn global_path_text(&self, path: &GlobalPath) -> String {
        let mut text = self
            .interner
            .resolve(self.hir.definitions().name(path.def))
            .to_owned();
        for step in &path.steps {
            match step {
                GlobalStep::Field(field) => {
                    text.push('.');
                    text.push_str(
                        self.interner
                            .resolve(self.hir.definitions().get(*field).name),
                    );
                }
                GlobalStep::TupleField(index) => text.push_str(&format!(".{index}")),
                GlobalStep::Index(index) => text.push_str(&format!("[{index}]")),
            }
        }
        text
    }

    /// A reference into a mutable static escapes its function.
    pub(crate) fn return_mutable_static_reference(&self, def: DefId, span: Span) {
        let name = self.interner.resolve(self.hir.definitions().name(def));
        self.dcx
            .error(format!(
                "cannot return a reference to the mutable static `{name}`"
            ))
            .code(codes::E5012.diag_code())
            .primary(span, "returned here")
            .help("use the reference only inside this function, and reborrow the static where it is needed")
            .emit();
    }

    /// A read reaches a place whose value was moved out.
    ///
    /// `moved` may be a prefix of `used`: reading `a.x` after `a` moved reports
    /// that `a` was moved, because that is the place the user has to reassign.
    pub(crate) fn use_of_moved_value(&self, used: &Place, moved: &Place, span: Span) {
        let used_name = self.place_text(used);
        let moved_name = self.place_text(moved);
        let message = if used_name == moved_name {
            format!("`{moved_name}` was moved and cannot be used here")
        } else {
            format!("cannot use `{used_name}` because `{moved_name}` was moved")
        };
        self.dcx
            .error(message)
            .code(codes::E5005.diag_code())
            .primary(span, "")
            .help("reassign the place before using it, or borrow instead of moving")
            .emit();
    }

    /// Whole-place borrow of a place with a moved field is not allowed.
    pub(crate) fn borrow_partially_moved(&self, place: &Place, span: Span) {
        let name = self.place_text(place);
        self.dcx
            .error(format!(
                "cannot borrow `{name}` because it is partially moved"
            ))
            .code(codes::E5006.diag_code())
            .primary(span, "")
            .help("borrow only the fields that are still initialized, or reinitialize the moved field")
            .emit();
    }

    /// Explains which place a shared loan blocks.
    ///
    /// A view names its operation, because the source has no source-level
    /// borrow expression to point at.
    fn shared_borrow_phrase(&self, loan: &Loan) -> String {
        if loan.cause.is_raw_view() {
            return self.view_phrase(loan);
        }
        "it is borrowed".to_owned()
    }

    /// Names a live view, including its source place when that place has a
    /// source-level name.
    ///
    /// A view created from an inline pointer expression borrows a compiler
    /// temporary; naming that temporary would only obscure the cause, so the
    /// phrase omits the place.
    fn view_phrase(&self, loan: &Loan) -> String {
        let description = loan.cause.description();
        match self.view_place(loan) {
            Some(place) => format!(
                "{} {description} of `{place}` is live",
                loan.cause.article()
            ),
            None => format!("{} {description} is live", loan.cause.article()),
        }
    }

    /// Returns the borrowed place when its root has a source-level name.
    fn view_place(&self, loan: &Loan) -> Option<String> {
        match loan.place.root {
            seal_mir::PlaceRoot::Local(local) => self
                .body
                .local(local)
                .name
                .map(|_| self.place_text(&loan.place)),
            seal_mir::PlaceRoot::Static(_) | seal_mir::PlaceRoot::Const(_) => {
                Some(self.place_text(&loan.place))
            }
        }
    }

    /// Explains which place an exclusive loan blocks.
    ///
    /// An access through a reference (`(*alias)`) names the storage it reaches,
    /// while the loan names the place the user borrowed; pointing at the loan's
    /// place is what makes the cause of the conflict obvious.
    fn exclusive_borrow_phrase(&self, access: &str, loan: &Loan) -> String {
        if loan.cause.is_raw_view() {
            return self.view_phrase(loan);
        }
        let borrowed = self.place_text(&loan.place);
        if borrowed == access {
            "it is exclusively borrowed".to_owned()
        } else {
            format!("`{borrowed}` is exclusively borrowed")
        }
    }

    /// Names the operation that created a loan.
    fn loan_origin_label(&self, loan: &Loan) -> String {
        let borrowed = self.place_text(&loan.place);
        match loan.cause {
            crate::loan::LoanCause::Borrow => {
                if loan.kind.is_exclusive() {
                    format!("exclusive borrow of `{borrowed}` occurs here")
                } else {
                    format!("borrow of `{borrowed}` occurs here")
                }
            }
            cause => match self.view_place(loan) {
                Some(place) => format!(
                    "{} {} creates a checked loan over `{place}` here",
                    cause.article(),
                    cause.description()
                ),
                None => format!(
                    "{} {} creates a checked loan here",
                    cause.article(),
                    cause.description()
                ),
            },
        }
    }

    /// Renders a place with source names, including field names.
    fn place_text(&self, place: &Place) -> String {
        let mut text = match place.root {
            seal_mir::PlaceRoot::Local(local) => self.name(local),
            seal_mir::PlaceRoot::Static(def) | seal_mir::PlaceRoot::Const(def) => self
                .interner
                .resolve(self.hir.definitions().name(def))
                .to_owned(),
        };
        for projection in &place.projections {
            match projection {
                Projection::Deref | Projection::RawDeref => {
                    text = format!("(*{text})");
                }
                Projection::Field(field)
                | Projection::VariantField { field, .. }
                | Projection::UnionField(field) => {
                    text.push('.');
                    text.push_str(
                        self.interner
                            .resolve(self.hir.definitions().get(*field).name),
                    );
                }
                Projection::TupleField(index) => text.push_str(&format!(".{index}")),
                Projection::Index {
                    constant: Some(index),
                    ..
                } => text.push_str(&format!("[{index}]")),
                Projection::Index { constant: None, .. } => text.push_str("[..]"),
            }
        }
        text
    }

    /// Returns the source name of a local, or a description of its role.
    ///
    /// Compiler-generated locals have no symbol; printing their slot index
    /// would leak an internal identifier into a user-facing diagnostic. The
    /// role tells the reader which value the conflict concerns.
    fn name(&self, local: seal_mir::LocalId) -> String {
        let declaration = self.body.local(local);
        if let Some(symbol) = declaration.name {
            return self.interner.resolve(symbol).to_owned();
        }
        match declaration.kind {
            LocalKind::Return => "return value".to_owned(),
            LocalKind::Arg => "argument value".to_owned(),
            LocalKind::Binding => "binding".to_owned(),
            LocalKind::Temp => "temporary value".to_owned(),
            LocalKind::DropFlag => "drop flag".to_owned(),
        }
    }
}
