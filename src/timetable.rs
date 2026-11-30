use std::ffi::{c_int, c_void};
use std::sync::OnceLock;

use pyo3::ffi;
use pyo3::prelude::*;
use pyo3::types::PyModule;

pub const MODULE_PATH: &str = "airflow.sdk.bases.timetable";

static TIMETABLE_MODULE: OnceLock<Py<PyModule>> = OnceLock::new();

unsafe extern "C" {
    fn PyObject_VisitManagedDict(
        object: *mut ffi::PyObject,
        visit: ffi::visitproc,
        arg: *mut c_void,
    ) -> c_int;
    fn PyObject_ClearManagedDict(object: *mut ffi::PyObject);
}

unsafe extern "C" fn traverse(
    slf: *mut ffi::PyObject,
    visit: ffi::visitproc,
    arg: *mut c_void,
) -> c_int {
    unsafe {
        let result = visit(ffi::Py_TYPE(slf).cast(), arg);
        if result != 0 {
            return result;
        }
        PyObject_VisitManagedDict(slf, visit, arg)
    }
}

unsafe extern "C" fn clear(slf: *mut ffi::PyObject) -> c_int {
    unsafe {
        PyObject_ClearManagedDict(slf);
    }
    0
}

unsafe extern "C" fn init(
    _slf: *mut ffi::PyObject,
    args: *mut ffi::PyObject,
    kwargs: *mut ffi::PyObject,
) -> c_int {
    let positional = unsafe { ffi::PyTuple_Size(args) };
    let keywords = if kwargs.is_null() {
        0
    } else {
        unsafe { ffi::PyDict_Size(kwargs) }
    };
    if positional != 0 || keywords != 0 {
        unsafe {
            ffi::PyErr_SetString(
                ffi::PyExc_TypeError,
                c"BaseTimetable() takes no arguments".as_ptr(),
            );
        }
        return -1;
    }
    0
}

unsafe extern "C" fn validate(
    _slf: *mut ffi::PyObject,
    _args: *mut ffi::PyObject,
) -> *mut ffi::PyObject {
    unsafe { ffi::Py_NewRef(ffi::Py_None()) }
}

struct MethodTable([ffi::PyMethodDef; 2]);

unsafe impl Sync for MethodTable {}

struct GetSetTable([ffi::PyGetSetDef; 2]);

unsafe impl Sync for GetSetTable {}

static GETSET: GetSetTable = GetSetTable([
    ffi::PyGetSetDef {
        name: c"__dict__".as_ptr(),
        get: Some(ffi::PyObject_GenericGetDict),
        set: Some(ffi::PyObject_GenericSetDict),
        doc: std::ptr::null(),
        closure: std::ptr::null_mut(),
    },
    ffi::PyGetSetDef {
        name: std::ptr::null(),
        get: None,
        set: None,
        doc: std::ptr::null(),
        closure: std::ptr::null_mut(),
    },
]);

static METHODS: MethodTable = MethodTable([
    ffi::PyMethodDef {
        ml_name: c"validate".as_ptr(),
        ml_meth: ffi::PyMethodDefPointer {
            PyCFunction: validate,
        },
        ml_flags: ffi::METH_NOARGS,
        ml_doc: c"Validate the timetable is correctly specified.".as_ptr(),
    },
    ffi::PyMethodDef::zeroed(),
]);

fn create_class<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    let mut slots = [
        ffi::PyType_Slot {
            slot: ffi::Py_tp_new,
            pfunc: ffi::PyType_GenericNew as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_init,
            pfunc: init as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_methods,
            pfunc: &raw const METHODS.0 as *const ffi::PyMethodDef as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_doc,
            pfunc: c"Base class inherited by all user-facing timetables.".as_ptr() as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_getset,
            pfunc: &raw const GETSET.0 as *const ffi::PyGetSetDef as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_traverse,
            pfunc: traverse as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_clear,
            pfunc: clear as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: 0,
            pfunc: std::ptr::null_mut(),
        },
    ];
    let mut spec = ffi::PyType_Spec {
        name: c"airflow.sdk.bases.timetable.BaseTimetable".as_ptr(),
        basicsize: 0,
        itemsize: 0,
        flags: (ffi::Py_TPFLAGS_DEFAULT
            | ffi::Py_TPFLAGS_BASETYPE
            | ffi::Py_TPFLAGS_HAVE_GC
            | ffi::Py_TPFLAGS_MANAGED_DICT) as u32,
        slots: slots.as_mut_ptr(),
    };
    let class =
        unsafe { Bound::<PyAny>::from_owned_ptr_or_err(py, ffi::PyType_FromSpec(&mut spec))? };
    class.setattr("__module__", MODULE_PATH)?;
    class.setattr("__qualname__", "BaseTimetable")?;
    class.setattr("can_be_scheduled", true)?;
    class.setattr("active_runs_limit", py.None())?;
    class.setattr("asset_condition", py.None())?;
    class.setattr("asset_triggered", false)?;
    class.setattr("asset_gated", false)?;
    class.setattr("partitioned_at_runtime", false)?;
    Ok(class)
}

pub fn module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    if let Some(module) = TIMETABLE_MODULE.get() {
        return Ok(module.bind(py).clone());
    }
    let module = create_module(py)?;
    let cached = TIMETABLE_MODULE.get_or_init(|| module.clone().unbind());
    Ok(cached.bind(py).clone())
}

fn create_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = PyModule::new(py, MODULE_PATH)?;
    module.add("BaseTimetable", create_class(py)?)?;
    Ok(module)
}
