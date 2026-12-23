use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jstring};

#[no_mangle]
pub extern "system" fn Java_com_manualaudiotoggle_MatCore_toggleAudio(
    mut env: JNIEnv,
    _class: JClass,
    enabled: jboolean,
) -> jboolean {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info)
    );
    log::info!("toggleAudio called with enabled={}", enabled);

    // TODO: Implement actual audio routing via AudioManager or SU
    // For now, return the input as acknowledgment
    enabled
}

#[no_mangle]
pub extern "system" fn Java_com_manualaudiotoggle_MatCore_getVersion(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let version = env.new_string(env!("CARGO_PKG_VERSION")).unwrap();
    version.into_raw()
}
