// SPDX-License-Identifier: BSD-2-Clause

use pyo3::{
    prelude::*,
    types::{PyList, PySet},
};

use crate::simulation::WASMSimulation;

#[pyclass]
pub struct WASMSimEngineRS {
    #[pyo3(get)]
    pub state: Py<WASMSimulation>,
    #[pyo3(get)]
    pub vcd_writers: Py<PyList>,
    pub fragment: Py<PyAny>,
    pub processes: Py<PySet>,
}

#[pymethods]
impl WASMSimEngineRS {
    #[new]
    pub fn new(
        state: Py<WASMSimulation>,
        fragment: Py<PyAny>,
        processes: Py<PySet>,
    ) -> PyResult<Self> {
        Python::attach(|py| {
            Ok(Self {
                state,
                fragment,
                processes,
                vcd_writers: PyList::empty(py).into(),
            })
        })
    }

    pub fn add_process(&mut self, process: Py<PyAny>) -> PyResult<()> {
        Python::attach(|py| self.processes.bind_borrowed(py).add(process))
    }

    fn step(&mut self, py: Python) -> PyResult<()> {
        // TODO: VCD
        let mut converged = false;
        while !converged {
            for process in self.processes.bind(py).iter() {
                if process.getattr("runnable")?.extract::<bool>()? {
                    process.setattr("runnable", false)?;
                    process.call_method0("run")?;
                }
            }

            converged = self.state.borrow_mut(py).commit(None)?;
        }

        Ok(())
    }

    pub fn advance(&mut self) -> PyResult<bool> {
        Python::attach(|py| {
            self.step(py)?;
            // timeline can now be fully rustified?
            self.state
                .borrow_mut(py)
                .timeline
                .borrow_mut(py)
                .advance()?;
            for process in self.processes.bind(py).iter() {
                if !process.getattr("passive")?.extract::<bool>()? {
                    return Ok(true);
                }
            }

            Ok(false)
        })
    }

    pub fn now(&self) -> f64 {
        Python::attach(|py| self.state.borrow(py).timeline.borrow(py).now)
    }
}
