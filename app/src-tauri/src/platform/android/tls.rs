use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::JObject;
use jni::EnvUnowned;

#[no_mangle]
pub extern "system" fn Java_com_miaoyww_nons_MainActivity_initTlsVerifier<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _this: JObject<'caller>,
    context: JObject<'caller>,
) {
    unowned_env
        .with_env(|env| -> Result<(), jni::errors::Error> {
            rustls_platform_verifier::android::init_with_env(env, context).inspect_err(|error| {
                log::error!("failed to initialize rustls-platform-verifier: {error:?}");
            })
        })
        .resolve::<ThrowRuntimeExAndDefault>();
}
