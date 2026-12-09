// Without the `classes` feature: no class can be defined (`class` raises
// `NotImplementedError`), so there are no instances, and these entry points
// of classes.rs only say "not a class" or "not enabled".

use super::{Interpreter, Kwargs, Value};
use crate::ast_parser::{BinOp, CmpOp};
use crate::heap::{Kind, ObjRef};
use crate::{Error, HardwareBridge, Output};

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    /// (no instances: the operators' fast paths compile to nothing)
    #[inline(always)]
    pub(super) fn as_instance(&self, _v: Value<'a>) -> Option<ObjRef> {
        None
    }

    pub(super) fn class_of(&self, _v: Value<'a>) -> Option<ObjRef> {
        None
    }

    pub(super) fn as_class(&self, _v: Value<'a>) -> Option<ObjRef> {
        None
    }

    pub(super) fn class_order(&mut self, _bases: ObjRef) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    pub(super) fn exception_root(&self, _class: ObjRef) -> Option<u8> {
        None
    }

    pub(super) fn derives_from(&self, _class: ObjRef, _of: ObjRef) -> bool {
        false
    }

    pub(super) fn has_class_method(&self, _obj: Value<'a>, _name: &str) -> bool {
        false
    }

    pub(super) fn object_attr(&self, _obj: Value<'a>, _name: &str) -> Option<Option<Value<'a>>> {
        None
    }

    pub(super) fn set_attr(
        &mut self,
        _obj: Value<'a>,
        _name: &'a str,
        _v: Value<'a>,
    ) -> Result<(), Error> {
        Err(Error::AttributeError)
    }

    pub(super) fn object_method(
        &mut self,
        _obj: Value<'a>,
        _name: &str,
        _args: &[Value<'a>],
        _kwargs: Kwargs<'_, 'a>,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn instantiate(
        &mut self,
        _class: ObjRef,
        _args: &[Value<'a>],
        _kwargs: Kwargs<'_, 'a>,
    ) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    /// `classmethod(f)` / `staticmethod(f)`.
    pub(super) fn method_wrapper(
        &mut self,
        _kind: Kind,
        _f: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    /// `property(fget, fset)`.
    pub(super) fn make_property(
        &mut self,
        _get: Value<'a>,
        _set: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    pub(super) fn property_get(
        &mut self,
        _obj: Value<'a>,
        _name: &str,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn property_method(
        &mut self,
        _p: ObjRef,
        _name: &str,
        _args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    /// `super()`.
    pub(super) fn make_super(&mut self) -> Result<Value<'a>, Error> {
        Err(Error::NotEnabled)
    }

    pub(super) fn call_dunder(
        &mut self,
        _obj: Value<'a>,
        _name: &str,
        _args: &[Value<'a>],
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn call_dunder_kw(
        &mut self,
        _obj: Value<'a>,
        _name: &str,
        _args: &[Value<'a>],
        _kwargs: Kwargs<'_, 'a>,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn custom_str(
        &mut self,
        _obj: Value<'a>,
        _repr: bool,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    // Operators: no instance has methods

    pub(super) fn instance_binop(
        &mut self,
        _op: BinOp,
        _lhs: Value<'a>,
        _rhs: Value<'a>,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn instance_inplace(
        &mut self,
        _op: BinOp,
        _lhs: Value<'a>,
        _rhs: Value<'a>,
    ) -> Option<Result<Value<'a>, Error>> {
        None
    }

    pub(super) fn instance_compare(
        &mut self,
        _op: CmpOp,
        _lhs: Value<'a>,
        _rhs: Value<'a>,
    ) -> Option<Result<bool, Error>> {
        None
    }

    pub(super) fn instance_truth(&mut self, _v: Value<'a>) -> Result<bool, Error> {
        Ok(true)
    }

    pub(super) fn instance_iter(&mut self, v: Value<'a>) -> Result<Value<'a>, Error> {
        Ok(v)
    }

    pub(super) fn instance_next(&mut self, _it: Value<'a>) -> Result<Option<Value<'a>>, Error> {
        Err(Error::TypeError)
    }
}
