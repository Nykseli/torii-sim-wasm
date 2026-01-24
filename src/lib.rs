// SPDX-License-Identifier: BSD-2-Clause

use pyo3::prelude::*;

mod engine;
mod memory;
mod runner;
mod simulation;
mod writer;

#[pymodule]
#[pyo3(name = "_wasm_engine")]
mod wasm_engine {
    use crate::engine;
    use crate::memory;
    use crate::runner;
    use crate::simulation;
    use crate::writer;
    use pyo3::prelude::*;

    #[pymodule_init]
    fn init(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("__version__", env!("CARGO_PKG_VERSION"))?;
        m.add_class::<engine::WASMSimEngineRS>()?;
        m.add_class::<memory::WASMValue>()?;
        m.add_class::<memory::WASMInstance>()?;
        m.add_class::<runner::WASMRunner>()?;
        m.add_class::<simulation::WASMSimulation>()?;
        m.add_class::<writer::VCDWriter>()?;
        Ok(())
    }
}
