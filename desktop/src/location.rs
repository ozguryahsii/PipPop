//! "Send location": one reading of where this device is, as precise as the
//! system can give it. Only ever taken when the user presses the button;
//! nothing is tracked or kept.
//!
//! Each system has its own location service (they may use GPS, Wi-Fi or
//! the mobile network to find the position):
//! iPhone: Core Location (through Tauri's geolocation plugin);
//! macOS: Core Location; Windows: Windows.Devices.Geolocation;
//! Linux: GeoClue (over D-Bus).

use serde::Serialize;

use crate::i18n::t;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    /// Radius in metres within which the true position lies (about 68%).
    pub accuracy: f64,
}

impl Position {
    fn checked(self) -> Result<Self, String> {
        let ok = self.lat.is_finite()
            && self.lon.is_finite()
            && self.lat.abs() <= 90.0
            && self.lon.abs() <= 180.0
            && !(self.lat == 0.0 && self.lon == 0.0);
        if ok {
            Ok(Position {
                accuracy: if self.accuracy.is_finite() && self.accuracy >= 0.0 {
                    self.accuracy
                } else {
                    0.0
                },
                ..self
            })
        } else {
            Err(not_found())
        }
    }
}

fn not_found() -> String {
    t(
        "Konum bulunamadı. Konum servisinin açık olduğundan emin ol ve tekrar dene.",
        "Your location could not be found. Make sure location services are on and try again.",
    )
}

fn denied() -> String {
    t(
        "PipPop'un konum izni yok. Sistem ayarlarından PipPop'a konum izni ver.",
        "PipPop has no permission to use your location. Allow it in the system settings.",
    )
}

/// How long to wait for a reading.
#[allow(dead_code)]
const TIMEOUT_SECS: u64 = 45;

pub async fn current(app: &tauri::AppHandle) -> Result<Position, String> {
    imp::current(app).await?.checked()
}

// ───────────────────────────── iPhone ─────────────────────────────

#[cfg(any(target_os = "ios", target_os = "android"))]
mod imp {
    use super::*;
    use tauri::plugin::PermissionState;
    use tauri_plugin_geolocation::{GeolocationExt, PositionOptions};

    pub async fn current(app: &tauri::AppHandle) -> Result<Position, String> {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let geo = app.geolocation();
            let status = geo.check_permissions().map_err(|e| e.to_string())?;
            if status.location != PermissionState::Granted {
                let status = geo.request_permissions(None).map_err(|e| e.to_string())?;
                if status.location != PermissionState::Granted {
                    return Err(denied());
                }
            }
            let p = geo
                .get_current_position(Some(PositionOptions {
                    enable_high_accuracy: true,
                    timeout: (TIMEOUT_SECS * 1000) as u32,
                    maximum_age: 0,
                }))
                .map_err(|_| not_found())?;
            Ok(Position {
                lat: p.coords.latitude,
                lon: p.coords.longitude,
                accuracy: p.coords.accuracy,
            })
        })
        .await
        .map_err(|_| not_found())?
    }
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};

    pub async fn current(_app: &tauri::AppHandle) -> Result<Position, String> {
        tauri::async_runtime::spawn_blocking(read)
            .await
            .map_err(|_| not_found())?
    }

    fn read() -> Result<Position, String> {
        let access = Geolocator::RequestAccessAsync()
            .and_then(|op| op.join())
            .map_err(|_| denied())?;
        if access != GeolocationAccessStatus::Allowed {
            return Err(denied());
        }
        let g = Geolocator::new().map_err(|_| not_found())?;
        let _ = g.SetDesiredAccuracy(PositionAccuracy::High);
        let pos = g
            .GetGeopositionAsync()
            .and_then(|op| op.join())
            .map_err(|_| not_found())?;
        let c = pos.Coordinate().map_err(|_| not_found())?;
        let p = c
            .Point()
            .and_then(|p| p.Position())
            .map_err(|_| not_found())?;
        Ok(Position {
            lat: p.Latitude,
            lon: p.Longitude,
            accuracy: c.Accuracy().unwrap_or(0.0),
        })
    }
}

// ───────────────────────────── macOS ─────────────────────────────

#[cfg(target_os = "macos")]
mod imp {
    //! Core Location answers through a delegate on the main thread; the
    //! answer is passed back over a channel.

    use super::*;
    use std::cell::RefCell;
    use std::sync::Mutex;

    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_core_location::{
        CLAuthorizationStatus, CLLocation, CLLocationManager, CLLocationManagerDelegate,
        kCLLocationAccuracyBest,
    };
    use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
    use tokio::sync::oneshot;

    type Reply = oneshot::Sender<Result<Position, String>>;

    pub struct Ivars {
        reply: Mutex<Option<Reply>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "PipPopLocationDelegate"]
        #[ivars = Ivars]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl CLLocationManagerDelegate for Delegate {
            #[unsafe(method(locationManager:didUpdateLocations:))]
            fn did_update(&self, _manager: &CLLocationManager, locations: &NSArray<CLLocation>) {
                if let Some(l) = locations.lastObject() {
                    // SAFETY: plain getters on a live CLLocation.
                    let (c, acc) = unsafe { (l.coordinate(), l.horizontalAccuracy()) };
                    self.answer(Ok(Position {
                        lat: c.latitude,
                        lon: c.longitude,
                        accuracy: acc,
                    }));
                }
            }

            #[unsafe(method(locationManager:didFailWithError:))]
            fn did_fail(&self, _manager: &CLLocationManager, error: &NSError) {
                // kCLErrorDenied is 1.
                self.answer(Err(if error.code() == 1 {
                    denied()
                } else {
                    not_found()
                }));
            }

            #[unsafe(method(locationManagerDidChangeAuthorization:))]
            fn did_change_authorization(&self, manager: &CLLocationManager) {
                ask_when_allowed(manager, self);
            }
        }
    );

    impl Delegate {
        fn answer(&self, result: Result<Position, String>) {
            if let Some(tx) = self.ivars().reply.lock().unwrap().take() {
                let _ = tx.send(result);
            }
            // The manager and this delegate stay in ACTIVE until the next
            // request replaces them (dropping them here, inside the
            // delegate's own callback, would free it while it runs).
        }
    }

    fn ask_when_allowed(manager: &CLLocationManager, delegate: &Delegate) {
        // SAFETY: Core Location calls on the main thread.
        unsafe {
            let status = manager.authorizationStatus();
            if status == CLAuthorizationStatus::NotDetermined {
                manager.requestWhenInUseAuthorization();
            } else if status == CLAuthorizationStatus::Denied
                || status == CLAuthorizationStatus::Restricted
            {
                delegate.answer(Err(denied()));
            } else {
                manager.requestLocation();
            }
        }
    }

    thread_local! {
        static ACTIVE: RefCell<Option<(Retained<CLLocationManager>, Retained<Delegate>)>> =
            const { RefCell::new(None) };
    }

    pub async fn current(app: &tauri::AppHandle) -> Result<Position, String> {
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            let mtm = MainThreadMarker::new().expect("main thread");
            let delegate: Retained<Delegate> = {
                let this = Delegate::alloc(mtm).set_ivars(Ivars {
                    reply: Mutex::new(Some(tx)),
                });
                // SAFETY: NSObject's init.
                unsafe { msg_send![super(this), init] }
            };
            // SAFETY: Core Location calls on the main thread.
            let manager = unsafe { CLLocationManager::new() };
            unsafe {
                manager.setDesiredAccuracy(kCLLocationAccuracyBest);
                manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            }
            ACTIVE.with(|a| *a.borrow_mut() = Some((manager.clone(), delegate.clone())));
            // The delegate is also told the authorization status right away;
            // asking here as well covers systems that do not.
            ask_when_allowed(&manager, &delegate);
        })
        .map_err(|_| not_found())?;
        match tokio::time::timeout(std::time::Duration::from_secs(TIMEOUT_SECS), rx).await {
            Ok(Ok(result)) => result,
            _ => Err(not_found()),
        }
    }
}

// ───────────────────────────── Linux ─────────────────────────────

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
mod imp {
    //! GeoClue 2 over the system D-Bus: make a client, ask for the best
    //! accuracy, wait for the first reading.

    use super::*;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedObjectPath;

    const SERVICE: &str = "org.freedesktop.GeoClue2";
    /// GeoClue's highest accuracy level ("exact").
    const ACCURACY_EXACT: u32 = 8;

    pub async fn current(_app: &tauri::AppHandle) -> Result<Position, String> {
        tauri::async_runtime::spawn_blocking(read)
            .await
            .map_err(|_| not_found())?
    }

    fn read() -> Result<Position, String> {
        let unavailable = || {
            t(
                "Bu bilgisayarda konum servisi (GeoClue) yok ya da kapalı.",
                "This computer has no location service (GeoClue), or it is off.",
            )
        };
        let conn = Connection::system().map_err(|_| unavailable())?;
        let manager = Proxy::new(
            &conn,
            SERVICE,
            "/org/freedesktop/GeoClue2/Manager",
            "org.freedesktop.GeoClue2.Manager",
        )
        .map_err(|_| unavailable())?;
        let client_path: OwnedObjectPath =
            manager.call("GetClient", &()).map_err(|_| unavailable())?;
        let client = Proxy::new(
            &conn,
            SERVICE,
            client_path.as_str(),
            "org.freedesktop.GeoClue2.Client",
        )
        .map_err(|_| unavailable())?;
        // The name of the installed .desktop file: GeoClue's agent shows it
        // when asking the user.
        client
            .set_property("DesktopId", "PipPop")
            .map_err(|_| denied())?;
        client
            .set_property("RequestedAccuracyLevel", ACCURACY_EXACT)
            .map_err(|_| denied())?;
        let mut updates = client
            .receive_signal("LocationUpdated")
            .map_err(|_| not_found())?;
        client
            .call::<_, _, ()>("Start", &())
            .map_err(|_| denied())?;

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(updates.next());
        });
        let msg = rx
            .recv_timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
            .ok()
            .flatten();
        let result = (|| {
            let msg = msg.ok_or_else(not_found)?;
            let (_old, new): (OwnedObjectPath, OwnedObjectPath) =
                msg.body().deserialize().map_err(|_| not_found())?;
            let loc = Proxy::new(
                &conn,
                SERVICE,
                new.as_str(),
                "org.freedesktop.GeoClue2.Location",
            )
            .map_err(|_| not_found())?;
            let get = |name: &str| -> Result<f64, String> {
                loc.get_property::<f64>(name).map_err(|_| not_found())
            };
            Ok(Position {
                lat: get("Latitude")?,
                lon: get("Longitude")?,
                accuracy: get("Accuracy")?,
            })
        })();
        let _ = client.call::<_, _, ()>("Stop", &());
        result
    }
}
