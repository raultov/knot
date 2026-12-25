namespace Acme.Auth;

public class AuthService
{
    public bool Login(string username, string password)
    {
        return !string.IsNullOrEmpty(username);
    }
}
