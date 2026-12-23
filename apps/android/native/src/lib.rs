//! What `Native.kt` calls. The connection itself is in `crates/pony-phone`.
#![cfg(target_os = "android")]

use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JObject, JString, JValue},
    sys::{JNI_FALSE, JNI_TRUE, jboolean, jint},
};
use pony_phone::{Notice, NoticeKind, Phone, Shell, State};
use tokio::runtime::Runtime;

struct Link {
    phone: Arc<Phone>,
    runtime: Runtime,
}

static LINK: OnceLock<Link> = OnceLock::new();

/// Tells `Native.Listener`.
struct Listener {
    vm: JavaVM,
    object: GlobalRef,
}

impl Listener {
    fn call(&self, tell: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<()>) {
        // The threads belong to the runtime and stay, so they are attached only once.
        let Ok(mut env) = self.vm.attach_current_thread_as_daemon() else {
            return;
        };
        let told = env.with_local_frame(8, |env| tell(env, self.object.as_obj()));
        if told.is_err() && env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
    }
}

const TEXT: &str = "Ljava/lang/String;";

impl Shell for Listener {
    fn message(&self, text: String) {
        self.call(|env, object| {
            let text = env.new_string(text)?;
            let types = format!("({TEXT})V");
            env.call_method(object, "onMessage", types, &[(&text).into()])?;
            Ok(())
        });
    }

    fn notice(&self, notice: Notice) {
        self.call(|env, object| {
            let kind = match notice.kind {
                NoticeKind::NeedsYou => 0,
                NoticeKind::Done => 1,
                NoticeKind::Settled => 2,
            };
            let session = env.new_string(notice.session_id)?;
            let title = env.new_string(notice.title)?;
            let project = env.new_string(notice.project)?;
            let types = format!("({TEXT}I{TEXT}{TEXT})V");
            let values = [
                (&session).into(),
                JValue::Int(kind),
                (&title).into(),
                (&project).into(),
            ];
            env.call_method(object, "onNotice", types, &values)?;
            Ok(())
        });
    }

    fn changed(&self, state: State) {
        self.call(|env, object| {
            let computer = match state.computer {
                Some(name) => env.new_string(name)?.into(),
                None => JObject::null(),
            };
            let types = format!("({TEXT}ZZ)V");
            let values = [
                (&computer).into(),
                JValue::Bool(state.connected.into()),
                JValue::Bool(state.follows.into()),
            ];
            env.call_method(object, "onState", types, &values)?;
            Ok(())
        });
    }
}

fn start(
    env: &mut JNIEnv,
    context: &JObject,
    listener: &JObject,
    file: &JString,
    name: &JString,
) -> Result<Link, String> {
    let text = |error: jni::errors::Error| error.to_string();
    let file: String = env.get_string(file).map_err(text)?.into();
    let name: String = env.get_string(name).map_err(text)?.into();
    let vm = env.get_java_vm().map_err(text)?;
    let context = env.new_global_ref(context).map_err(text)?;
    // SAFETY: the machine and the application's context stay until the process ends, because the
    // reference is never given back.
    unsafe {
        iroh::dns::install_android_jni_context(
            vm.get_java_vm_pointer().cast::<c_void>(),
            context.as_obj().as_raw().cast::<c_void>(),
        );
    }
    std::mem::forget(context);
    let object = env.new_global_ref(listener).map_err(text)?;
    let shell = Arc::new(Listener { vm, object });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let phone = Phone::new(PathBuf::from(file), name, shell)?;
    phone.set_visible(false);
    runtime.spawn(phone.clone().run());
    Ok(Link { phone, runtime })
}

/// Returns the name of the computer, or `null` if the phone is not paired.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_pony_app_Native_start<'a>(
    mut env: JNIEnv<'a>,
    _: JClass,
    context: JObject,
    listener: JObject,
    file: JString,
    name: JString,
) -> JObject<'a> {
    if LINK.get().is_none() {
        match start(&mut env, &context, &listener, &file, &name) {
            Ok(link) => drop(LINK.set(link)),
            Err(error) => {
                let _ = env.throw_new("java/lang/IllegalStateException", error);
                return JObject::null();
            }
        }
    }
    let computer = LINK.get().and_then(|link| link.phone.state().computer);
    match computer.and_then(|name| env.new_string(name).ok()) {
        Some(name) => name.into(),
        None => JObject::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_pony_app_Native_send(mut env: JNIEnv, _: JClass, text: JString) {
    if let Some(link) = LINK.get()
        && let Ok(text) = env.get_string(&text)
    {
        let _runtime = link.runtime.enter();
        link.phone.send(&String::from(text));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_pony_app_Native_setVisible(_: JNIEnv, _: JClass, on: jboolean) {
    if let Some(link) = LINK.get() {
        link.phone.set_visible(on != JNI_FALSE);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_pony_app_Native_networkChanged(_: JNIEnv, _: JClass) {
    if let Some(link) = LINK.get() {
        let phone = link.phone.clone();
        link.runtime
            .spawn(async move { phone.network_changed().await });
    }
}

/// Waits until the computer was asked, or until the time is over.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_pony_app_Native_check(
    _: JNIEnv,
    _: JClass,
    seconds: jint,
) -> jboolean {
    let limit = Duration::from_secs(seconds.max(0) as u64);
    let link = LINK.get();
    let done = link.is_some_and(|link| link.runtime.block_on(link.phone.check(limit)));
    if done { JNI_TRUE } else { JNI_FALSE }
}
