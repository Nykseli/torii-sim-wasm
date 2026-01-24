use std::{
    collections::HashMap,
    hash::Hash,
    ops::{Deref, DerefMut},
    sync::{Arc, Mutex, RwLock},
};

use pyo3::{exceptions::PyValueError, prelude::*, types::PySet};

use crate::memory::{WASMInstance, WASMValue};

trait PyHasher {
    fn py_hash(&self) -> PyResult<PyObjHash>;
}

impl PyHasher for Py<PyAny> {
    fn py_hash(&self) -> PyResult<PyObjHash> {
        self.try_into()
    }
}

pub struct PyObjHash {
    pub hash: isize,
    pub obj: Py<PyAny>,
}

impl TryFrom<&Py<PyAny>> for PyObjHash {
    type Error = PyErr;

    fn try_from(value: &Py<PyAny>) -> Result<Self, Self::Error> {
        Python::attach(|py| {
            let hash = value.bind(py).hash()?;
            let value = value.clone_ref(py);
            Ok(Self { hash, obj: value })
        })
    }
}

impl Hash for PyObjHash {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_isize(self.hash);
    }
}

impl PartialEq for PyObjHash {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

impl Eq for PyObjHash {}

impl Deref for PyObjHash {
    type Target = Py<PyAny>;

    fn deref(&self) -> &Self::Target {
        &self.obj
    }
}

impl DerefMut for PyObjHash {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.obj
    }
}

#[pyclass]
pub struct WASMTimeline {
    #[pyo3(get)]
    pub now: f64,
    /// isize is the hash value of Python object
    pub deadlines: HashMap<isize, (f64, Py<PyAny>)>,
}

#[pymethods]
impl WASMTimeline {
    #[new]
    fn new() -> Self {
        Self {
            now: 0.0,
            deadlines: HashMap::new(),
        }
    }

    pub fn reset(&mut self) {
        self.now = 0.0;
        self.deadlines.clear();
    }

    pub fn at(&mut self, run_at: f64, process: Py<PyAny>) -> PyResult<()> {
        Python::attach(|py| {
            let hash = process.bind(py).hash()?;
            if self.deadlines.contains_key(&hash) {
                return Err(PyValueError::new_err("Process already in deadline list"));
            }

            // deadlines.set_item(process, run_at)?;
            self.deadlines.insert(hash, (run_at, process));
            Ok(())
        })
    }

    pub fn delay(&mut self, delay_by: Option<f64>, process: Py<PyAny>) -> PyResult<()> {
        let run_at = if let Some(delay_by) = delay_by {
            self.now + delay_by
        } else {
            self.now
        };

        self.at(run_at, process)
    }

    pub fn advance(&mut self) -> PyResult<bool> {
        let mut nearest_processes: HashMap<isize, Py<PyAny>> = HashMap::new();
        let mut nearest_deadline: Option<f64> = None;

        for (hash, (deadline, process)) in self.deadlines.iter() {
            if nearest_deadline.is_none_or(|nd| *deadline <= nd) {
                if *deadline < self.now {
                    return Err(PyValueError::new_err(
                        "Deadline of is behind our current state",
                    ));
                }

                if nearest_deadline.is_some_and(|nd| *deadline < nd) {
                    nearest_processes.clear();
                }

                // nearest_processes.insert(*process);
                Python::attach(|py| {
                    nearest_processes.insert(*hash, process.clone_ref(py));
                });
                nearest_deadline = Some(*deadline);
            }
        }

        if nearest_processes.is_empty() {
            return Ok(false);
        }

        Python::attach(|py| {
            for (hash, process) in nearest_processes {
                process.bind(py).setattr("runnable", true)?;
                self.deadlines.remove(&hash);
            }

            // NOTE: this is either a bug or the original python is doing something that it shouldn't
            // so it's important that we catch the unwrap if neares_deadline is actually none here
            self.now = nearest_deadline.unwrap();
            Ok(true)
        })
    }
}

#[pyclass]
pub struct WASMSignalState {
    pub signal: Py<PyAny>,
    #[pyo3(get)]
    pub curr: WASMValue,
    #[pyo3(get)]
    pub next: WASMValue,
    pub waiters: Arc<RwLock<HashMap<PyObjHash, Option<u64>>>>,
    pub pending: Arc<RwLock<Vec<Self>>>,
}

#[pymethods]
impl WASMSignalState {
    fn update(&mut self, value: u64) -> PyResult<()> {
        if self.next.get() != value {
            return self.set(value);
        }

        return Ok(());
    }
}

impl WASMSignalState {
    fn new(
        instance: &WASMInstance,
        index: usize,
        signal: Py<PyAny>,
        pending: Arc<RwLock<Vec<Self>>>,
    ) -> PyResult<Self> {
        Python::attach(|py| {
            let signal_size = signal.bind(py).len()? as u64;
            let value = signal.bind(py).getattr("reset")?.extract::<u64>()?;
            Ok(Self {
                pending,
                signal,
                waiters: Arc::new(RwLock::new(HashMap::new())),
                curr: WASMValue::new(instance, signal_size, index * 2, value),
                next: WASMValue::new(instance, signal_size, index * 2 + 1, value),
            })
        })
    }

    fn set(&mut self, value: u64) -> PyResult<()> {
        self.next.set(value);
        self.pending.write().unwrap().push(self.py_clone());
        Ok(())
    }

    fn commit(&mut self) -> PyResult<bool> {
        if self.curr.get() == self.next.get() {
            return Ok(false);
        }

        self.curr.set(self.next.get());
        Python::attach(|py| {
            let mut awoken_any = false;
            for (process, trigger) in self.waiters.write().unwrap().iter_mut() {
                if let Some(trigger) = trigger {
                    if *trigger != self.curr.get() {
                        continue;
                    }
                }

                awoken_any = true;
                process.bind(py).setattr("runnable", true)?;
            }
            Ok(awoken_any)
        })
    }

    fn py_clone(&self) -> Self {
        Python::attach(|py| Self {
            curr: self.curr,
            next: self.next,
            signal: self.signal.clone_ref(py),
            pending: self.pending.clone(),
            waiters: self.waiters.clone(),
        })
    }
}

#[pyclass]
pub struct WASMSimulation {
    pub timeline: WASMTimeline,
    pub pending: Arc<RwLock<Vec<WASMSignalState>>>,
    pub signals: Py<PyAny>,
    pub slots: Vec<WASMSignalState>,
    // memory needs to be ArcMutex so we can have thread safe copies of
    // without having to rely on python references
    pub memory: Arc<Mutex<WASMInstance>>,
}

#[pymethods]
impl WASMSimulation {
    #[new]
    pub fn new(signals: Py<PyAny>) -> Self {
        Self {
            timeline: WASMTimeline::new(),
            signals,
            slots: Vec::new(),
            // TODO: return error instead of unwrap
            // pending: PySet::empty(py).unwrap().into(),
            pending: Arc::new(RwLock::new(Vec::new())),
            memory: Arc::new(Mutex::new(WASMInstance::new())),
        }
    }

    fn get_signal(&mut self, signal: Py<PyAny>) -> PyResult<usize> {
        Python::attach(|py| {
            let index = self.signals.bind(py).get_item(signal.clone_ref(py));
            if let Ok(index) = index {
                index.extract()
            } else {
                // assuming the error is always keyerror
                let index = self.signals.bind(py).len()?;
                self.slots.push(WASMSignalState::new(
                    &self.memory.lock().unwrap(),
                    index,
                    signal.clone_ref(py),
                    self.pending.clone(),
                )?);
                self.signals
                    .bind(py)
                    .set_item(signal.clone_ref(py), index)?;
                Ok(index)
            }
        })
    }

    fn get_slot(&self, index: usize) -> WASMSignalState {
        self.slots[index].py_clone()
    }

    pub fn commit(&mut self, changed: Option<Py<PySet>>) -> PyResult<bool> {
        let mut converged = true;
        let pending = &mut self.pending.write().unwrap();
        for signal_state in pending.iter_mut() {
            if signal_state.commit()? {
                converged = false;
            }
        }
        //
        if let Some(changed) = changed {
            // TODO: the update function should be added to Pyo3
            // changed.bind(py).update(self.pending.bind(py));

            // TODO: changed can be a rust type now
            // changed
            // .bind(py)
            // .call_method1("update", (self.pending.bind(py),))?;
        }

        // self.pending.bind(py).clear();
        // self.pending.write().unwrap().clear();
        pending.clear();

        Ok(converged)
    }

    fn wait_interval(&mut self, process: Py<PyAny>, interval: Option<f64>) -> PyResult<()> {
        self.timeline.delay(interval, process)
    }

    #[pyo3(signature = (process, signal, *, trigger = None))]
    fn add_trigger(
        &mut self,
        process: Py<PyAny>,
        signal: Py<PyAny>,
        trigger: Option<u64>,
    ) -> PyResult<()> {
        let index = self.get_signal(signal)?;
        let mut waiters = self.slots[index].waiters.write().unwrap();
        if waiters
            .get(&process.py_hash()?)
            .is_some_and(|value| *value == trigger)
        {
            return Err(PyErr::new::<PyValueError, _>(
                "Unable to add trigger for process!",
            ));
        }

        waiters.insert(process.py_hash()?, trigger);
        Ok(())
    }

    fn remove_trigger(&mut self, process: Py<PyAny>, signal: Py<PyAny>) -> PyResult<()> {
        let index = self.get_signal(signal)?;
        let mut waiters = self.slots[index].waiters.write().unwrap();
        if waiters.get(&process.py_hash()?).is_none() {
            return Err(PyErr::new::<PyValueError, _>(
                "Unable to remove trigger for process that's not in the slot list",
            ));
        }

        waiters.remove(&process.py_hash()?);
        Ok(())
    }

    // TODO: remove this callback from WASMRunner and handle it inside WASMRunner
    pub fn set_slot(&mut self, index: u64, value: u64) -> PyResult<()> {
        self.slots[index as usize].set(value)?;
        Ok(())
    }
}
