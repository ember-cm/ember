use ember_protocol::{Data, Grants, Packed, Reply, from_body};

pub struct Call<'a> {
    pub code: &'a str,
    pub module: &'a str,
    pub args: &'a [u8],
    pub check: bool,
    pub grants: Grants,
}

fn need_code() -> Reply {
    Reply::from(ember_modules::Outcome {
        changed: false,
        failed: false,
        skipped: None,
        changes: Vec::new(),
        data: Data::Map(vec![("need_code".to_owned(), Data::Bool(true))]),
    })
}

#[derive(Debug, Default)]
pub struct External {
    modules: Option<ember_wasm::Modules>,
}

impl External {
    pub fn run(
        &mut self,
        session: &mut ember_modules::Session,
        call: Call<'_>,
    ) -> Result<Reply, String> {
        let args = from_body::<Packed>(call.args)
            .and_then(Packed::unpack)
            .map_err(|error| error.to_string())?;
        let dir = ember_modules::cache("modules")?;
        let modules = match &mut self.modules {
            Some(modules) => modules,
            None => self.modules.insert(ember_wasm::Modules::new()?),
        };
        let mut overlay = session.take_files();
        let ran = modules.run(
            &dir,
            ember_wasm::Call {
                code: call.code,
                module: call.module,
                args,
                check: call.check,
                grants: call.grants,
            },
            &mut overlay,
        );
        session.restore_files(overlay);
        match ran {
            ember_wasm::Ran::Missing => Ok(need_code()),
            ember_wasm::Ran::Done(reply) => reply,
        }
    }
}
