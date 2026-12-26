//! GPU use and temperature from Windows' own graphics counters, the ones Task
//! Manager shows. They need no driver library in this process.
//!
//! * GPU use: each engine of the chip (3D, copy, video, ...) counts the time it
//!   was busy. The busiest engine's share since the last reading is the use.
//! * Temperature: the chip's main sensor, as the driver reports it to Windows.

use std::mem::size_of;
use std::time::Instant;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics,
    D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERREGISTRYINFO, D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER,
    D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMT_QUERYSTATISTICS,
    D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_NODE, D3DKMT_SEGMENTSIZEINFO,
    KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERREGISTRYINFO, KMTQAITYPE_GETSEGMENTSIZE,
    KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;

/// Fills `T` with one kind of information about a graphics chip.
fn query<T: Default>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
    let mut data = T::default();
    let mut request = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: (&raw mut data).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    // SAFETY: the callers pair each kind with its documented structure.
    unsafe { D3DKMTQueryAdapterInfo(&mut request) }
        .is_ok()
        .then_some(data)
}

/// The graphics chip with the most memory of its own: in a laptop with two
/// chips that is the one games run on.
pub struct Gpu {
    adapter: u32,
    luid: LUID,
    pub name: String,
    engines: u32,
    /// When the last reading was taken and each engine's busy time then.
    last: Option<(Instant, Vec<i64>)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct GpuReading {
    pub use_percent: Option<f64>,
    pub celsius: Option<f64>,
}

impl Gpu {
    pub fn find() -> Option<Self> {
        let mut list = [D3DKMT_ADAPTERINFO::default(); 16];
        let mut request = D3DKMT_ENUMADAPTERS2 {
            NumAdapters: list.len() as u32,
            pAdapters: list.as_mut_ptr(),
        };
        // SAFETY: the list is as long as the request says.
        if unsafe { D3DKMTEnumAdapters2(&mut request) }.is_err() {
            return None;
        }
        let found = &list[..request.NumAdapters as usize];
        let best = found
            .iter()
            .filter_map(|a| {
                let size: D3DKMT_SEGMENTSIZEINFO = query(a.hAdapter, KMTQAITYPE_GETSEGMENTSIZE)?;
                (size.DedicatedVideoMemorySize > 0).then_some((size.DedicatedVideoMemorySize, a))
            })
            .max_by_key(|(memory, _)| *memory)
            .map(|(_, a)| *a);
        for a in found {
            if best.is_none_or(|b| b.hAdapter != a.hAdapter) {
                close(a.hAdapter);
            }
        }
        let best = best?;

        let name = NameInfo::read(best.hAdapter).unwrap_or_default();
        let mut gpu = Self {
            adapter: best.hAdapter,
            luid: best.AdapterLuid,
            name,
            engines: 0,
            last: None,
        };
        // SAFETY: an adapter query fills in the adapter part of the union.
        gpu.engines = unsafe {
            let mut request = gpu.request();
            request.Type = D3DKMT_QUERYSTATISTICS_ADAPTER;
            if D3DKMTQueryStatistics(&raw mut request).is_ok() {
                request.QueryResult.AdapterInformation.NodeCount
            } else {
                0
            }
        };
        Some(gpu)
    }

    fn request(&self) -> D3DKMT_QUERYSTATISTICS {
        D3DKMT_QUERYSTATISTICS {
            AdapterLuid: self.luid,
            ..Default::default()
        }
    }

    /// Busy time of every engine since the PC started, in units of 100 ns.
    fn busy_times(&self) -> Option<Vec<i64>> {
        (0..self.engines)
            .map(|engine| {
                let mut request = self.request();
                request.Type = D3DKMT_QUERYSTATISTICS_NODE;
                request.Anonymous.QueryNode.NodeId = engine;
                // SAFETY: a node query fills in the node part of the union.
                unsafe {
                    D3DKMTQueryStatistics(&raw mut request).is_ok().then_some({
                        request
                            .QueryResult
                            .NodeInformation
                            .GlobalInformation
                            .RunningTime
                    })
                }
            })
            .collect()
    }

    pub fn read(&mut self) -> GpuReading {
        let now = Instant::now();
        let busy = self.busy_times();
        let use_percent = match (&self.last, &busy) {
            (Some((then, old)), Some(new)) => {
                busiest_percent(old, new, now.duration_since(*then).as_secs_f64())
            }
            _ => None,
        };
        self.last = busy.map(|b| (now, b));
        let celsius = query::<D3DKMT_ADAPTER_PERFDATA>(self.adapter, KMTQAITYPE_ADAPTERPERFDATA)
            .filter(|d| d.Temperature > 0)
            // Reported in tenths of a degree.
            .map(|d| f64::from(d.Temperature) / 10.0);
        GpuReading {
            use_percent,
            celsius,
        }
    }

    /// Forget the last reading, so the next one does not average over a break.
    pub fn restart(&mut self) {
        self.last = None;
    }
}

fn busiest_percent(old: &[i64], new: &[i64], seconds: f64) -> Option<f64> {
    if seconds <= 0.0 {
        return None;
    }
    old.iter()
        .zip(new)
        .map(|(a, b)| (b - a).max(0) as f64 / 1e7 / seconds * 100.0)
        .reduce(f64::max)
        .map(|p| p.min(100.0))
}

struct NameInfo;

impl NameInfo {
    fn read(adapter: u32) -> Option<String> {
        // Too large for the derived Default, so it is zeroed by hand.
        // SAFETY: plain character arrays; all zeros is valid.
        let mut data: D3DKMT_ADAPTERREGISTRYINFO = unsafe { std::mem::zeroed() };
        let mut request = D3DKMT_QUERYADAPTERINFO {
            hAdapter: adapter,
            Type: KMTQAITYPE_ADAPTERREGISTRYINFO,
            pPrivateDriverData: (&raw mut data).cast(),
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERREGISTRYINFO>() as u32,
        };
        // SAFETY: the structure belongs to this kind of request.
        if unsafe { D3DKMTQueryAdapterInfo(&mut request) }.is_err() {
            return None;
        }
        let text = String::from_utf16_lossy(&data.AdapterString);
        Some(text.split('\0').next().unwrap_or_default().to_owned())
    }
}

fn close(adapter: u32) {
    // SAFETY: closes a handle we were given.
    let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: adapter }) };
}

impl Drop for Gpu {
    fn drop(&mut self) {
        close(self.adapter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_is_the_busiest_engine_not_the_sum() {
        // Half a second: 0.4 s busy on one engine, 0.2 s on another.
        let p = busiest_percent(&[0, 100], &[4_000_000, 2_000_100], 0.5).unwrap();
        assert!((p - 80.0).abs() < 1e-9);
    }

    #[test]
    fn use_stays_between_0_and_100() {
        assert_eq!(busiest_percent(&[10], &[5], 1.0), Some(0.0));
        assert_eq!(busiest_percent(&[0], &[20_000_000], 1.0), Some(100.0));
        assert_eq!(busiest_percent(&[], &[], 1.0), None);
        assert_eq!(busiest_percent(&[0], &[1], 0.0), None);
    }
}
