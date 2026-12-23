//! Zero-runtime no-JIT stubs for `#![no_std]` (`maxos-browser-lumen` runs bytecode + tree-walker only).
#![allow(dead_code)]

pub(crate) mod jit {
    pub(crate) const FRAME_BUF: usize = 64;
    pub(crate) const N_HELPERS: usize = 1;

    pub(crate) struct JitCode {
        pub(crate) max_stack: usize,
    }

    pub(crate) struct JitCtx;

    #[repr(C)]
    pub(crate) struct SpFlag {
        pub(crate) sp: usize,
        pub(crate) flag: usize,
    }

    pub(crate) fn helper_table() -> [usize; N_HELPERS] {
        [0; N_HELPERS]
    }

    pub(crate) fn compile_hot(
        _interp: &mut crate::interpreter::Interp,
        _chunk: &crate::bytecode::Chunk,
    ) -> Option<alloc::rc::Rc<JitCode>> {
        None
    }

    pub(crate) fn direct_array(_chunk: &crate::bytecode::Chunk) -> bool {
        false
    }

    pub(crate) fn run(
        _interp: &mut crate::interpreter::Interp,
        _chunk: &crate::bytecode::Chunk,
        _code: &JitCode,
        _closure: Option<&crate::value::Gc>,
        _this_val: crate::value::Value,
        _args: &[crate::value::Value],
    ) -> crate::interpreter::ExecResult {
        unreachable!("JIT disabled in no_std")
    }

    pub(crate) fn run_moved(
        _interp: &mut crate::interpreter::Interp,
        _chunk: &crate::bytecode::Chunk,
        _code: &JitCode,
        _closure: Option<&crate::value::Gc>,
        _this_val: crate::value::Value,
        _args: &[crate::value::Value],
    ) -> crate::interpreter::ExecResult {
        unreachable!("JIT disabled in no_std")
    }

    pub(crate) fn run_moved_env(
        _interp: &mut crate::interpreter::Interp,
        _chunk: &crate::bytecode::Chunk,
        _code: &JitCode,
        _closure: Option<&crate::value::Gc>,
        _this_val: crate::value::Value,
        _args: &[crate::value::Value],
    ) -> crate::interpreter::ExecResult {
        unreachable!("JIT disabled in no_std")
    }

    pub(crate) fn run_moved_shared(
        _interp: &mut crate::interpreter::Interp,
        _chunk: &crate::bytecode::Chunk,
        _code: &JitCode,
        _closure: Option<&crate::value::Gc>,
        _this_val: crate::value::Value,
        _args: &[crate::value::Value],
    ) -> crate::interpreter::ExecResult {
        unreachable!("JIT disabled in no_std")
    }

    pub(crate) mod x64 {
        pub(crate) mod background {
            pub(crate) struct Pending;
        }
    }

    pub(crate) mod kernels {
        pub(crate) mod arguments {
            pub(crate) fn analyze(_ops: &[crate::bytecode::Op], _slot: usize) -> Option<()> {
                None
            }
        }
        pub(crate) mod bigint_loop {
            pub(crate) struct Plan;
        }
        pub(crate) mod graph {
            pub(crate) struct Code;
            pub(crate) mod private {
                pub(crate) struct Code;
                pub(crate) fn run(
                    _interp: &mut crate::interpreter::Interp,
                    _func: &crate::ast::Function,
                    _env: &crate::interpreter::Env,
                    _args: &[crate::value::Value],
                ) -> crate::interpreter::ExecResult {
                    unreachable!("JIT disabled in no_std")
                }
            }
            pub(crate) fn local_inputs(_chunk: &crate::bytecode::Chunk) -> bool {
                false
            }
            pub(crate) fn compile_call(
                _interp: &mut crate::interpreter::Interp,
                _chunk: &crate::bytecode::Chunk,
                _receiver: &crate::value::Value,
                _args: &[crate::value::Value],
            ) -> Option<crate::interpreter::ExecResult> {
                None
            }
        }
        pub(crate) mod trace {
            #[derive(Default)]
            pub(crate) struct Cache;
            pub(crate) struct Code;
            pub(crate) fn run(
                _interp: &mut crate::interpreter::Interp,
                _chunk: &crate::bytecode::Chunk,
                _this_slot: &crate::value::Value,
                _inputs: &[crate::value::Value],
            ) -> Option<crate::interpreter::ExecResult> {
                None
            }
        }
    }
}

pub(crate) mod jit_ir {
    #[derive(Clone, Copy)]
    pub(crate) enum CmpKind {
        Lt,
        Le,
        Gt,
        Ge,
        Eq,
        StrictEq,
        Ne,
        StrictNe,
    }
}
