//! `/usd`, `/euro`, `/yen`, `/pln` and `/cad`: an amount converted into the other currencies.

use crate::{
    bot::Bot,
    framework::{Command, CommandError, Ctx, Entry, Reply},
    services::currency::{self, Currency},
    sync::read,
};

/// One command per currency, each converting through [`currency::CurrencyRates::convert`].
macro_rules! currency_commands {
    ($($command:ident = $name:literal, $currency:path, $description:literal;)*) => {
        $(
            crate::command! {
                #[doc = $description]
                pub struct $command as $name {
                    /// Amount to convert
                    amount: f64,
                }
            }

            impl Command<Bot> for $command {
                fn run(self, cx: Ctx<'_, Bot>) -> impl Future<Output = Result<Reply, CommandError>> + Send {
                    std::future::ready(Ok(convert(cx.state, self.amount, $currency)))
                }
            }
        )*

        /// The entries of every currency command.
        pub fn entries() -> [Entry<Bot>; 5] {
            [$(Entry::of::<$command>()),*]
        }
    };
}

currency_commands! {
    Usd = "usd", currency::USD, "Convert USD to other currencies";
    Euro = "euro", currency::EUR, "Convert EUR to other currencies";
    Yen = "yen", currency::JPY, "Convert JPY (Yen) to other currencies";
    Pln = "pln", currency::PLN, "Convert PLN (Polish Złoty) to other currencies";
    Cad = "cad", currency::CAD, "Convert CAD (Canadian Dollar) to other currencies";
}

fn convert(bot: &Bot, amount: f64, from: Currency) -> Reply {
    Reply::new(read(&bot.currency).convert(amount, from))
}
